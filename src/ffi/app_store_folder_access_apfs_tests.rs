//! Ignored production-path checks for invocation-owned disposable APFS images.

#![cfg(test)]
#![cfg(target_os = "macos")]

use super::{
    CancellationToken, EmeraldEngine, EmeraldError, FfiCleanupOptions, FfiFeature,
    FfiProgressCallback, FfiProgressInfo, FfiScanIssueReason, FfiScanTerminal,
    FfiSelectedDownloadsReview,
};
use crate::cleaner::FileIdentity;
use crate::scanner::downloads::{
    DownloadsScanner, SelectedDownloadsBudget, SelectedDownloadsProgressPhase,
};
use plist::Value as PlistValue;
use std::collections::HashMap;
use std::fmt::Debug;
use std::fs;
use std::io::Cursor;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const REQUIRED_ENVIRONMENT: &[&str] = &[
    "EMERALD_APFS_IMAGE_PATH",
    "EMERALD_APFS_DEVICE",
    "EMERALD_APFS_MOUNT",
    "EMERALD_APFS_VOLUME_UUID",
    "EMERALD_APFS_INVOCATION_DIR",
    "EMERALD_APFS_RUN_ID",
    "EMERALD_APFS_OWNERSHIP_MARKER",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FixtureAvailability {
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FixtureEntryBound {
    ExactTenThousand,
    OverTenThousand,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FixtureKind {
    Normal,
    Trash,
    ReadOnly,
    Unmounted,
    Symlink,
    Replacement,
    Bounds,
    VolumeLoss,
}

impl FixtureKind {
    fn from_environment() -> Result<Self, String> {
        match required_environment("EMERALD_APFS_FIXTURE_KIND")?.as_str() {
            "normal" => Ok(Self::Normal),
            "trash" => Ok(Self::Trash),
            "read-only" => Ok(Self::ReadOnly),
            "unmounted" => Ok(Self::Unmounted),
            "symlink" => Ok(Self::Symlink),
            "replacement" => Ok(Self::Replacement),
            "bounds" => Ok(Self::Bounds),
            "volume-loss" => Ok(Self::VolumeLoss),
            _ => Err("fixture kind is not in the closed inventory".into()),
        }
    }

    fn directory_name(self) -> &'static str {
        match self {
            Self::Normal => "NormalReview",
            Self::Trash => "TrashReview",
            Self::ReadOnly => "ReadOnlyReview",
            Self::Unmounted => "UnmountedReview",
            Self::Symlink => "SymlinkReview",
            Self::Replacement => "ReplacementReview",
            Self::Bounds => "BoundsReview",
            Self::VolumeLoss => "VolumeLossReview",
        }
    }
}

#[derive(Debug)]
struct ApfsReviewItem {
    item_id: String,
    location_label: String,
    default_selected: bool,
}

#[derive(Debug)]
struct ApfsReview {
    items: Vec<ApfsReviewItem>,
    scanned_count: u64,
    terminal: FfiScanTerminal,
    issue_reasons: Vec<FfiScanIssueReason>,
    cleanup_available: bool,
}

impl From<FfiSelectedDownloadsReview> for ApfsReview {
    fn from(review: FfiSelectedDownloadsReview) -> Self {
        Self {
            items: review
                .items
                .into_iter()
                .map(|item| ApfsReviewItem {
                    item_id: item.candidate_id,
                    location_label: item.location_label,
                    default_selected: item.default_selected,
                })
                .collect(),
            scanned_count: review.scanned_count,
            terminal: review.terminal,
            issue_reasons: review.issue_reasons,
            cleanup_available: review.cleanup_available,
        }
    }
}

#[derive(Debug)]
struct ApfsCleanupResult {
    cleaned_count: u64,
    errors: Vec<String>,
}

#[derive(Debug)]
struct FixtureUnavailableTruth {
    availability: FixtureAvailability,
    scanner_invocations: u64,
}

#[derive(Debug)]
struct SymlinkObservation {
    review: ApfsReview,
    sentinel_inode_opened: bool,
    sentinel_inode_returned: bool,
}

#[derive(Debug)]
struct ReplacementObservation {
    review: ApfsReview,
    replacement_inode_in_any_preview: bool,
}

#[derive(Debug)]
struct EntryBoundMetrics {
    first_progress_millis: u128,
    scan_millis: u128,
    rss_growth_bytes: u64,
    open_fd_delta: usize,
}

#[derive(Debug)]
struct EntryBoundObservation {
    review: ApfsReview,
    metrics: EntryBoundMetrics,
}

#[derive(Clone)]
struct BoundObject {
    path: PathBuf,
    identity: FileIdentity,
}

struct FixtureNode {
    path: PathBuf,
}

impl FixtureNode {
    fn exists(&self) -> bool {
        self.path.exists()
    }
}

trait VolumeDetach: Send + Sync {
    fn detach_verified_fixture(&self, fixture: &ApfsFixture) -> Result<(), String>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DetachFixtureIdentity {
    invocation_directory: PathBuf,
    run_id: String,
    ownership_marker: PathBuf,
    image_path: PathBuf,
    device: String,
    mount: PathBuf,
    volume_uuid: String,
}

#[derive(Debug)]
struct CountingVolumeDetach {
    calls: std::sync::atomic::AtomicU64,
    identities: Mutex<Vec<DetachFixtureIdentity>>,
    result: Result<(), String>,
    remove_mount: bool,
}

impl CountingVolumeDetach {
    fn succeeding(remove_mount: bool) -> Self {
        Self {
            calls: std::sync::atomic::AtomicU64::new(0),
            identities: Mutex::new(Vec::new()),
            result: Ok(()),
            remove_mount,
        }
    }

    fn failing(message: &str) -> Self {
        Self {
            calls: std::sync::atomic::AtomicU64::new(0),
            identities: Mutex::new(Vec::new()),
            result: Err(message.to_owned()),
            remove_mount: false,
        }
    }
}

impl VolumeDetach for CountingVolumeDetach {
    fn detach_verified_fixture(&self, fixture: &ApfsFixture) -> Result<(), String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.identities
            .lock()
            .expect("record fake detach identity")
            .push(DetachFixtureIdentity {
                invocation_directory: fixture.invocation_directory.clone(),
                run_id: fixture.run_id.clone(),
                ownership_marker: fixture.ownership_marker.clone(),
                image_path: fixture.image_path.clone(),
                device: fixture.device.clone(),
                mount: fixture.mount.clone(),
                volume_uuid: fixture.volume_uuid.clone(),
            });
        if self.remove_mount {
            fs::rename(
                &fixture.mount,
                fixture.invocation_directory.join("detached-mount"),
            )
            .map_err(|_| "fake fixture mount could not be detached".to_owned())?;
        }
        self.result.clone()
    }
}

struct SystemVolumeDetach;

impl VolumeDetach for SystemVolumeDetach {
    fn detach_verified_fixture(&self, fixture: &ApfsFixture) -> Result<(), String> {
        let library = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("scripts/verification/app-store-folder-access-harness-lib.sh");
        let status = Command::new("/bin/bash")
            .args([
                "-c",
                r#"source "$1" && folder_access_safe_force_detach_owned_image "$2" "$3" "$4" "$5" "$6" "$7" "$8""#,
                "folder-access-apfs-detach",
            ])
            .arg(library)
            .arg(&fixture.invocation_directory)
            .arg(&fixture.run_id)
            .arg(&fixture.ownership_marker)
            .arg(&fixture.image_path)
            .arg(&fixture.device)
            .arg(&fixture.mount)
            .arg(&fixture.volume_uuid)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|_| "verified detach process could not start".to_owned())?;
        status
            .success()
            .then_some(())
            .ok_or_else(|| "verified detach contract rejected the fixture".to_owned())
    }
}

struct NoopProgress;

impl FfiProgressCallback for NoopProgress {
    fn on_progress(&self, _progress: FfiProgressInfo) {}
}

#[derive(Clone, Copy)]
enum FixtureIdentityVerification {
    System,
    Hermetic,
}

struct ApfsFixture {
    image_path: PathBuf,
    device: String,
    mount: PathBuf,
    volume_uuid: String,
    invocation_directory: PathBuf,
    run_id: String,
    ownership_marker: PathBuf,
    selected_root: PathBuf,
    engine: EmeraldEngine,
    authority_id: Mutex<Option<String>>,
    bindings: Mutex<HashMap<String, BoundObject>>,
    detacher: Arc<dyn VolumeDetach>,
    identity_verification: FixtureIdentityVerification,
    _hermetic_guard: Option<tempfile::TempDir>,
}

impl ApfsFixture {
    fn from_environment() -> Result<Self, String> {
        for name in REQUIRED_ENVIRONMENT {
            let _ = required_environment(name)?;
        }
        let kind = FixtureKind::from_environment()?;
        let invocation_directory =
            canonical_directory(&required_environment("EMERALD_APFS_INVOCATION_DIR")?)?;
        let image_path = canonical_regular_file(&required_environment("EMERALD_APFS_IMAGE_PATH")?)?;
        let mount = canonical_directory(&required_environment("EMERALD_APFS_MOUNT")?)?;
        let ownership_marker =
            canonical_regular_file(&required_environment("EMERALD_APFS_OWNERSHIP_MARKER")?)?;
        let device = required_environment("EMERALD_APFS_DEVICE")?;
        let volume_uuid = required_environment("EMERALD_APFS_VOLUME_UUID")?;
        let run_id = required_environment("EMERALD_APFS_RUN_ID")?;

        if !run_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
            || run_id.is_empty()
            || !device.starts_with("/dev/disk")
            || !volume_uuid
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        {
            return Err("fixture identity fields are invalid".into());
        }
        let invocation_metadata = fs::metadata(&invocation_directory)
            .map_err(|_| "fixture invocation metadata is unavailable")?;
        if invocation_metadata.uid() != unsafe { libc::getuid() }
            || invocation_metadata.permissions().mode() & 0o777 != 0o700
            || !strict_descendant(&invocation_directory, &image_path)
            || !strict_descendant(&invocation_directory, &ownership_marker)
            || !strict_descendant(&invocation_directory, &mount)
            || fs::read(&ownership_marker).map_err(|_| "fixture marker is unreadable")?
                != run_id.as_bytes()
        {
            return Err("fixture ownership record is invalid".into());
        }
        verify_mount_identity(&mount, &device, &volume_uuid)?;

        let selected_root = mount
            .join("fixtures")
            .join(&run_id)
            .join(kind.directory_name());
        let selected_root = if kind == FixtureKind::Bounds {
            canonical_directory(&selected_root.join("ExactTenThousand").to_string_lossy())?
                .parent()
                .ok_or_else(|| "fixture bounds root is invalid".to_owned())?
                .to_path_buf()
        } else {
            canonical_directory(&selected_root.to_string_lossy())?
        };
        if !strict_descendant(&mount, &selected_root)
            || fs::metadata(&selected_root)
                .map_err(|_| "fixture root metadata is unavailable")?
                .dev()
                != fs::metadata(&mount)
                    .map_err(|_| "fixture mount metadata is unavailable")?
                    .dev()
        {
            return Err("fixture root is outside the verified volume".into());
        }

        Ok(Self {
            image_path,
            device,
            mount,
            volume_uuid,
            invocation_directory,
            run_id,
            ownership_marker,
            selected_root,
            engine: EmeraldEngine::new(),
            authority_id: Mutex::new(None),
            bindings: Mutex::new(HashMap::new()),
            detacher: Arc::new(SystemVolumeDetach),
            identity_verification: FixtureIdentityVerification::System,
            _hermetic_guard: None,
        })
    }

    fn hermetic(detacher: Arc<dyn VolumeDetach>, entries: usize) -> Self {
        let guard = tempfile::tempdir().expect("hermetic fixture directory");
        let invocation_directory = guard.path().join("invocation");
        fs::create_dir(&invocation_directory).expect("hermetic invocation");
        fs::set_permissions(&invocation_directory, fs::Permissions::from_mode(0o700))
            .expect("hermetic invocation permissions");
        let invocation_directory = invocation_directory
            .canonicalize()
            .expect("canonical hermetic invocation");
        let run_id = "hermetic-run-id".to_owned();
        let ownership_marker = invocation_directory.join("ownership.marker");
        fs::write(&ownership_marker, &run_id).expect("hermetic marker");
        let ownership_marker = ownership_marker
            .canonicalize()
            .expect("canonical hermetic marker");
        let image_path = invocation_directory.join("owned.sparseimage");
        fs::write(&image_path, b"synthetic-not-a-disk-image").expect("hermetic image marker");
        let image_path = image_path
            .canonicalize()
            .expect("canonical hermetic image marker");
        let mount = invocation_directory.join("mount");
        let selected_root = mount
            .join("fixtures")
            .join(&run_id)
            .join(FixtureKind::VolumeLoss.directory_name());
        fs::create_dir_all(&selected_root).expect("hermetic selected root");
        for index in 0..entries {
            fs::write(
                selected_root.join(format!("entry-{index:03}.dmg")),
                b"fixture",
            )
            .expect("hermetic selected entry");
        }
        let mount = mount.canonicalize().expect("canonical hermetic mount");
        let selected_root = selected_root
            .canonicalize()
            .expect("canonical hermetic selected root");

        Self {
            image_path,
            device: "/dev/disk-hermetic-fixture".to_owned(),
            mount,
            volume_uuid: "HERMETIC-FIXTURE-UUID".to_owned(),
            invocation_directory,
            run_id,
            ownership_marker,
            selected_root,
            engine: EmeraldEngine::new(),
            authority_id: Mutex::new(None),
            bindings: Mutex::new(HashMap::new()),
            detacher,
            identity_verification: FixtureIdentityVerification::Hermetic,
            _hermetic_guard: Some(guard),
        }
    }

    fn ensure_volume_identity(&self) -> Result<(), String> {
        match self.identity_verification {
            FixtureIdentityVerification::System => {
                verify_mount_identity(&self.mount, &self.device, &self.volume_uuid)
            }
            FixtureIdentityVerification::Hermetic => Ok(()),
        }
    }

    fn register_root(&self, root: &Path) -> Result<String, String> {
        let authority = self
            .engine
            .register_selected_root(root.to_string_lossy().into_owned())
            .map_err(|_| "selected root registration was unavailable")?;
        *self
            .authority_id
            .lock()
            .map_err(|_| "fixture authority state is unavailable")? =
            Some(authority.authority_id.clone());
        Ok(authority.authority_id)
    }

    fn bind_review(&self, root: &Path, review: FfiSelectedDownloadsReview) -> ApfsReview {
        let mut bindings = self.bindings.lock().expect("fixture bindings");
        bindings.clear();
        for item in &review.items {
            let path = root.join(&item.display_name);
            if let Ok(identity) = FileIdentity::capture(&path) {
                bindings.insert(item.candidate_id.clone(), BoundObject { path, identity });
            }
        }
        review.into()
    }

    fn scan_root(&self, root: &Path) -> Result<ApfsReview, String> {
        self.ensure_volume_identity()?;
        let authority_id = self.register_root(root)?;
        let review = self
            .engine
            .scan_downloads_selected_root(
                authority_id,
                90,
                Box::new(NoopProgress),
                &CancellationToken::new(),
            )
            .map_err(|_| "selected Downloads scan failed")?;
        Ok(self.bind_review(root, review))
    }

    fn scan_selected_downloads(&self) -> Result<ApfsReview, String> {
        self.scan_root(&self.selected_root)
    }

    fn trash_ids(&self, ids: Vec<String>) -> Result<ApfsCleanupResult, String> {
        self.ensure_volume_identity()?;
        let authority_id = self
            .authority_id
            .lock()
            .map_err(|_| "fixture authority state is unavailable")?
            .clone()
            .ok_or_else(|| "fixture has no reviewed authority".to_owned())?;
        let result = {
            self.engine
                .test_cleanup_selected_storage_with_mutation_entitlement(
                    authority_id,
                    ids,
                    FfiCleanupOptions {
                        use_trash: true,
                        secure_delete: false,
                        force: false,
                        dry_run: false,
                    },
                    FfiFeature::DownloadsClean,
                )
        }
        .map_err(|_| "selected Downloads cleanup was rejected")?;
        Ok(ApfsCleanupResult {
            cleaned_count: result.files_deleted,
            errors: result.errors,
        })
    }

    fn unselected_sibling(&self) -> FixtureNode {
        FixtureNode {
            path: self
                .selected_root
                .join("emerald-folder-access-sibling.fixture"),
        }
    }

    fn original_exists_for(&self, item_id: &str) -> bool {
        self.bindings
            .lock()
            .ok()
            .and_then(|bindings| bindings.get(item_id).cloned())
            .is_some_and(|bound| {
                FileIdentity::capture(&bound.path).is_ok_and(|current| current == bound.identity)
            })
    }

    fn trash_contains_bound_object_for(&self, item_id: &str) -> bool {
        let Some(bound) = self
            .bindings
            .lock()
            .ok()
            .and_then(|bindings| bindings.get(item_id).cloned())
        else {
            return false;
        };
        let trash_roots = [
            self.mount
                .join(".Trashes")
                .join(unsafe { libc::getuid() }.to_string()),
            self.mount
                .join("fixtures")
                .join(&self.run_id)
                .join("RunnerHome/.Trash"),
        ];
        trash_roots.into_iter().any(|trash_root| {
            walkdir::WalkDir::new(trash_root)
                .follow_links(false)
                .into_iter()
                .filter_map(Result::ok)
                .filter(|entry| entry.file_type().is_file())
                .any(|entry| {
                    FileIdentity::capture(entry.path())
                        .is_ok_and(|identity| identity.object_key() == bound.identity.object_key())
                })
        })
    }

    fn every_original_still_exists(&self) -> bool {
        self.bindings
            .lock()
            .map(|bindings| {
                !bindings.is_empty()
                    && bindings.values().all(|bound| {
                        FileIdentity::capture(&bound.path)
                            .is_ok_and(|current| current == bound.identity)
                    })
            })
            .unwrap_or(false)
    }

    fn scan_with_detach_after_progress(&self, progress: u64) -> Result<ApfsReview, String> {
        self.ensure_volume_identity()?;
        let authority_id = self.register_root(&self.selected_root)?;
        let detached = Arc::new(AtomicBool::new(false));
        let detach_result = Arc::new(Mutex::new(None));
        let detacher = Arc::clone(&self.detacher);
        let review = self
            .engine
            .test_scan_selected_downloads_with_progress(&authority_id, 90, |event| {
                if event.phase == SelectedDownloadsProgressPhase::Classifying
                    && event.classified_entries >= progress
                    && !detached.swap(true, Ordering::SeqCst)
                {
                    *detach_result.lock().expect("detach result") =
                        Some(detacher.detach_verified_fixture(self));
                }
            })
            .map_err(|_| "selected Downloads detach scan failed")?;
        detach_result
            .lock()
            .map_err(|_| "detach result is unavailable")?
            .take()
            .ok_or_else(|| "detach progress threshold was not reached".to_owned())??;
        Ok(review.into())
    }

    fn scan_after_verified_detach_before_registration(
        &self,
    ) -> Result<FixtureUnavailableTruth, String> {
        self.ensure_volume_identity()?;
        self.detacher.detach_verified_fixture(self)?;
        let scanner_invocations = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let observed = Arc::clone(&scanner_invocations);
        let result = self
            .engine
            .test_register_and_scan_selected_downloads_with_dispatch_observer(
                self.selected_root.to_string_lossy().into_owned(),
                90,
                move || {
                    observed.fetch_add(1, Ordering::SeqCst);
                },
            );
        match result {
            Err(EmeraldError::InputUnavailable { .. }) => Ok(FixtureUnavailableTruth {
                availability: FixtureAvailability::Unavailable,
                scanner_invocations: scanner_invocations.load(Ordering::SeqCst),
            }),
            Err(_) => Err("detached selected root returned unexpected typed failure".into()),
            Ok(_) => Err("detached selected root unexpectedly scanned".into()),
        }
    }

    fn scan_symlink_escape(&self) -> Result<SymlinkObservation, String> {
        self.ensure_volume_identity()?;
        let sentinel = self
            .selected_root
            .parent()
            .ok_or_else(|| "fixture sentinel parent is unavailable".to_owned())?
            .join("OutsideSentinel")
            .join("emerald-folder-access-outside.fixture");
        let sentinel_identity = FileIdentity::capture(&sentinel)
            .map_err(|_| "fixture sentinel identity is unavailable")?;
        let root_identity = FileIdentity::capture(&self.selected_root)
            .map_err(|_| "fixture root identity is unavailable")?;
        let opened = Arc::new(Mutex::new(Vec::new()));
        let opened_capture = Arc::clone(&opened);
        let outcome = DownloadsScanner::new()
            .scan_selected_root_controlled_with_open_inspector(
                &self.selected_root,
                &root_identity,
                SelectedDownloadsBudget::default(),
                || false,
                |_| {},
                move |identity| {
                    opened_capture
                        .lock()
                        .expect("opened identities")
                        .push(identity.clone())
                },
            )
            .map_err(|_| "symlink inspection scan failed")?;
        let sentinel_inode_opened = opened
            .lock()
            .map_err(|_| "opened identities are unavailable")?
            .iter()
            .any(|identity| identity.object_key() == sentinel_identity.object_key());
        let sentinel_inode_returned = outcome
            .candidates
            .iter()
            .any(|candidate| candidate.identity.object_key() == sentinel_identity.object_key());
        let review = self.scan_selected_downloads()?;
        Ok(SymlinkObservation {
            review,
            sentinel_inode_opened,
            sentinel_inode_returned,
        })
    }

    fn scan_with_replacement_after_collection(&self) -> Result<ReplacementObservation, String> {
        self.ensure_volume_identity()?;
        let authority_id = self.register_root(&self.selected_root)?;
        let moved = self
            .selected_root
            .parent()
            .ok_or_else(|| "replacement parent is unavailable".to_owned())?
            .join("ReplacementOriginal");
        if moved.exists() {
            return Err("replacement fixture was already consumed".into());
        }
        let selected_root = self.selected_root.clone();
        let replacement_identity = Arc::new(Mutex::new(None));
        let replacement_capture = Arc::clone(&replacement_identity);
        let review = self
            .engine
            .test_scan_selected_downloads_with_publication_observer(&authority_id, 90, move || {
                fs::rename(&selected_root, &moved).expect("move owned fixture root");
                fs::create_dir(&selected_root).expect("create owned replacement root");
                let replacement = selected_root.join("replace-me.dmg");
                fs::write(&replacement, b"replacement-object")
                    .expect("write owned replacement object");
                *replacement_capture.lock().expect("replacement identity") =
                    FileIdentity::capture(&replacement).ok();
            })
            .map_err(|_| "selected Downloads replacement scan failed")?;
        let replacement_was_created = replacement_identity
            .lock()
            .map_err(|_| "replacement identity is unavailable")?
            .is_some();
        if !replacement_was_created {
            return Err("replacement observer did not run".into());
        }
        Ok(ReplacementObservation {
            review: review.into(),
            replacement_inode_in_any_preview: self.engine.test_downloads_has_cleanup_preview(),
        })
    }

    fn scan_entry_bound(&self, bound: FixtureEntryBound) -> Result<EntryBoundObservation, String> {
        self.ensure_volume_identity()?;
        let directory = match bound {
            FixtureEntryBound::ExactTenThousand => "ExactTenThousand",
            FixtureEntryBound::OverTenThousand => "OverTenThousand",
        };
        let root = canonical_directory(&self.selected_root.join(directory).to_string_lossy())?;
        let authority_id = self.register_root(&root)?;
        let rss_before = current_rss_bytes();
        let fd_before = open_fd_count();
        let started = Instant::now();
        let first_progress = Arc::new(Mutex::new(None));
        let first_capture = Arc::clone(&first_progress);
        let review = self
            .engine
            .test_scan_selected_downloads_with_progress(&authority_id, 90, |_| {
                first_capture
                    .lock()
                    .expect("first progress")
                    .get_or_insert_with(|| started.elapsed());
            })
            .map_err(|_| "selected Downloads entry-bound scan failed")?;
        let elapsed = started.elapsed();
        let first = first_progress
            .lock()
            .map_err(|_| "first progress is unavailable")?
            .ok_or_else(|| "entry-bound scan emitted no progress".to_owned())?;
        let metrics = EntryBoundMetrics {
            first_progress_millis: first.as_millis(),
            scan_millis: elapsed.as_millis(),
            rss_growth_bytes: current_rss_bytes().saturating_sub(rss_before),
            open_fd_delta: open_fd_count().saturating_sub(fd_before),
        };
        println!(
            "APFS_METRICS bound={bound:?} first_progress_ms={} scan_ms={} rss_growth_bytes={} open_fd_delta={}",
            metrics.first_progress_millis,
            metrics.scan_millis,
            metrics.rss_growth_bytes,
            metrics.open_fd_delta
        );
        Ok(EntryBoundObservation {
            review: review.into(),
            metrics,
        })
    }

    fn location_labels_are_safe(&self, review: &ApfsReview) -> bool {
        review.items.iter().all(|item| {
            !item.location_label.is_empty()
                && item.location_label.chars().count() <= 128
                && !item.location_label.contains('/')
                && !item.location_label.contains('\\')
                && !item.location_label.contains(':')
        })
    }

    fn public_debug_output_is_redacted<T: Debug>(&self, value: &T) -> bool {
        let public = format!("{value:?}");
        let private_values = [
            self.image_path.to_string_lossy(),
            self.mount.to_string_lossy(),
            self.invocation_directory.to_string_lossy(),
            self.ownership_marker.to_string_lossy(),
        ];
        private_values
            .iter()
            .all(|value| !public.contains(value.as_ref()))
            && !public.contains("/Users/")
            && !public.contains("/Volumes/")
            && !public.contains("file://")
            && REQUIRED_ENVIRONMENT
                .iter()
                .all(|name| !public.contains(name))
    }
}

fn required_environment(name: &str) -> Result<String, String> {
    let value = std::env::var(name).map_err(|_| "required fixture environment is missing")?;
    if value.is_empty()
        || value.contains(['\0', '\n', '\r', '\t'])
        || value.contains(['*', '?', '['])
    {
        return Err("required fixture environment is invalid".into());
    }
    Ok(value)
}

fn canonical_directory(path: &str) -> Result<PathBuf, String> {
    let raw = Path::new(path);
    if !raw.is_absolute() || raw.is_symlink() || !raw.is_dir() {
        return Err("fixture directory is invalid".into());
    }
    raw.canonicalize()
        .map_err(|_| "fixture directory cannot be canonicalized".into())
}

fn canonical_regular_file(path: &str) -> Result<PathBuf, String> {
    let raw = Path::new(path);
    if !raw.is_absolute() || raw.is_symlink() || !raw.is_file() {
        return Err("fixture file is invalid".into());
    }
    raw.canonicalize()
        .map_err(|_| "fixture file cannot be canonicalized".into())
}

fn strict_descendant(parent: &Path, child: &Path) -> bool {
    child != parent && child.starts_with(parent)
}

fn verify_mount_identity(mount: &Path, device: &str, volume_uuid: &str) -> Result<(), String> {
    let output = Command::new("/usr/sbin/diskutil")
        .args(["info", "-plist"])
        .arg(mount)
        .output()
        .map_err(|_| "fixture identity tool could not start")?;
    if !output.status.success() || !output.stderr.is_empty() {
        return Err("fixture identity tool rejected the mount".into());
    }
    let plist = PlistValue::from_reader_xml(Cursor::new(output.stdout))
        .map_err(|_| "fixture identity output is malformed")?;
    let dictionary = plist
        .as_dictionary()
        .ok_or_else(|| "fixture identity output is malformed".to_owned())?;
    let actual_device = dictionary
        .get("DeviceNode")
        .and_then(PlistValue::as_string)
        .ok_or_else(|| "fixture identity output is incomplete".to_owned())?;
    let actual_mount = dictionary
        .get("MountPoint")
        .and_then(PlistValue::as_string)
        .ok_or_else(|| "fixture identity output is incomplete".to_owned())?;
    let actual_uuid = dictionary
        .get("VolumeUUID")
        .and_then(PlistValue::as_string)
        .ok_or_else(|| "fixture identity output is incomplete".to_owned())?;
    let filesystem = dictionary
        .get("FilesystemType")
        .and_then(PlistValue::as_string)
        .ok_or_else(|| "fixture identity output is incomplete".to_owned())?;
    let actual_mount = canonical_directory(actual_mount)?;
    if actual_device != device
        || actual_mount != mount
        || actual_uuid != volume_uuid
        || !filesystem.eq_ignore_ascii_case("apfs")
    {
        return Err("fixture identity does not match its ownership record".into());
    }
    Ok(())
}

fn open_fd_count() -> usize {
    fs::read_dir("/dev/fd")
        .map(|entries| entries.count())
        .unwrap_or(0)
}

fn current_rss_bytes() -> u64 {
    let system = sysinfo::System::new_all();
    sysinfo::get_current_pid()
        .ok()
        .and_then(|pid| system.process(pid))
        .map(sysinfo::Process::memory)
        .unwrap_or(0)
}

#[test]
fn fixture_volume_detach_waits_for_progress_and_uses_exact_identity_once() {
    let below_threshold = Arc::new(CountingVolumeDetach::succeeding(false));
    let fixture = ApfsFixture::hermetic(below_threshold.clone(), 63);
    assert!(fixture.scan_with_detach_after_progress(64).is_err());
    assert_eq!(below_threshold.calls.load(Ordering::SeqCst), 0);

    let detacher = Arc::new(CountingVolumeDetach::succeeding(false));
    let fixture = ApfsFixture::hermetic(detacher.clone(), 128);
    fixture
        .scan_with_detach_after_progress(64)
        .expect("fake detach must succeed at the configured progress threshold");

    assert_eq!(detacher.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        detacher.identities.lock().unwrap().as_slice(),
        &[DetachFixtureIdentity {
            invocation_directory: fixture.invocation_directory.clone(),
            run_id: fixture.run_id.clone(),
            ownership_marker: fixture.ownership_marker.clone(),
            image_path: fixture.image_path.clone(),
            device: fixture.device.clone(),
            mount: fixture.mount.clone(),
            volume_uuid: fixture.volume_uuid.clone(),
        }]
    );
}

#[test]
fn fixture_volume_detach_propagates_fake_error_once() {
    let detacher = Arc::new(CountingVolumeDetach::failing("synthetic detach rejection"));
    let fixture = ApfsFixture::hermetic(detacher.clone(), 128);

    let error = fixture
        .scan_with_detach_after_progress(64)
        .expect_err("fake detach error must propagate");

    assert_eq!(error, "synthetic detach rejection");
    assert_eq!(detacher.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn fixture_detached_before_registration_observes_zero_real_scan_dispatches() {
    let detacher = Arc::new(CountingVolumeDetach::succeeding(true));
    let fixture = ApfsFixture::hermetic(detacher.clone(), 1);

    let truth = fixture
        .scan_after_verified_detach_before_registration()
        .expect("detached fixture must produce unavailable truth");

    assert_eq!(truth.availability, FixtureAvailability::Unavailable);
    assert_eq!(truth.scanner_invocations, 0);
    assert_eq!(detacher.calls.load(Ordering::SeqCst), 1);
}

#[test]
#[ignore = "requires disposable APFS fixture owned by the matrix runner"]
fn selected_downloads_trash_is_one_shot_and_preserves_unselected_sibling() {
    let fixture = ApfsFixture::from_environment().expect("verified fixture");
    let review = fixture.scan_selected_downloads().expect("review");
    let chosen = review.items.first().expect("selected item").item_id.clone();
    let sibling = fixture.unselected_sibling();

    let result = fixture
        .trash_ids(vec![chosen.clone()])
        .expect("trash result");
    assert_eq!(result.cleaned_count, 1);
    assert!(result.errors.is_empty());
    assert!(!fixture.original_exists_for(&chosen));
    assert!(fixture.trash_contains_bound_object_for(&chosen));
    assert!(sibling.exists());
    assert!(fixture.trash_ids(vec![chosen]).is_err());
}

#[test]
#[ignore = "requires disposable read-only APFS fixture owned by the matrix runner"]
fn selected_downloads_read_only_scan_succeeds_and_cleanup_does_not() {
    let fixture = ApfsFixture::from_environment().expect("verified fixture");
    let review = fixture.scan_selected_downloads().expect("read-only scan");
    assert_eq!(review.terminal, FfiScanTerminal::Completed);
    assert!(!review.items.is_empty());

    let ids = review
        .items
        .iter()
        .map(|item| item.item_id.clone())
        .collect();
    let result = fixture.trash_ids(ids).expect("typed cleanup result");
    assert_eq!(result.cleaned_count, 0);
    assert!(!result.errors.is_empty());
    assert!(fixture.every_original_still_exists());
}

#[test]
#[ignore = "requires disposable APFS detach seam owned by the matrix runner"]
fn selected_downloads_volume_loss_retains_partial_truth() {
    let fixture = ApfsFixture::from_environment().expect("verified fixture");
    let review = fixture
        .scan_with_detach_after_progress(64)
        .expect("typed partial review");
    assert_eq!(review.terminal, FfiScanTerminal::Partial);
    assert!(review
        .issue_reasons
        .contains(&FfiScanIssueReason::IdentityChanged));
    assert!(!review.items.is_empty());
    assert!(!review.cleanup_available);
    assert!(fixture.public_debug_output_is_redacted(&review));
}

#[test]
#[ignore = "requires disposable APFS fixture owned by the matrix runner"]
fn selected_downloads_normal_apfs_review_is_completed_and_redacted() {
    let fixture = ApfsFixture::from_environment().expect("verified fixture");
    let review = fixture.scan_selected_downloads().expect("normal review");

    assert_eq!(review.terminal, FfiScanTerminal::Completed);
    assert!(!review.items.is_empty());
    assert!(review.items.iter().all(|item| !item.default_selected));
    assert!(fixture.location_labels_are_safe(&review));
    assert!(fixture.public_debug_output_is_redacted(&review));
}

#[test]
#[ignore = "requires disposable APFS fixture owned by the matrix runner"]
fn selected_downloads_unmounted_before_registration_never_scans() {
    let fixture = ApfsFixture::from_environment().expect("verified fixture");
    let truth = fixture
        .scan_after_verified_detach_before_registration()
        .expect("typed unavailable truth");

    assert_eq!(truth.availability, FixtureAvailability::Unavailable);
    assert_eq!(truth.scanner_invocations, 0);
    assert!(fixture.public_debug_output_is_redacted(&truth));
}

#[test]
#[ignore = "requires disposable APFS fixture owned by the matrix runner"]
fn selected_downloads_symlink_escape_never_publishes_outside_object() {
    let fixture = ApfsFixture::from_environment().expect("verified fixture");
    let observation = fixture
        .scan_symlink_escape()
        .expect("symlink escape observation");

    assert_eq!(observation.review.terminal, FfiScanTerminal::Completed);
    assert!(!observation.sentinel_inode_opened);
    assert!(!observation.sentinel_inode_returned);
    assert!(fixture.public_debug_output_is_redacted(&observation.review));
}

#[test]
#[ignore = "requires disposable APFS fixture owned by the matrix runner"]
fn selected_downloads_replacement_never_becomes_candidate() {
    let fixture = ApfsFixture::from_environment().expect("verified fixture");
    let observation = fixture
        .scan_with_replacement_after_collection()
        .expect("replacement observation");

    assert_eq!(observation.review.terminal, FfiScanTerminal::Partial);
    assert!(observation
        .review
        .issue_reasons
        .contains(&FfiScanIssueReason::IdentityChanged));
    assert!(!observation.replacement_inode_in_any_preview);
    assert!(!observation.review.cleanup_available);
    assert!(fixture.public_debug_output_is_redacted(&observation.review));
}

#[test]
#[ignore = "requires disposable APFS fixture owned by the matrix runner"]
fn selected_downloads_apfs_entry_bounds_are_exact() {
    let fixture = ApfsFixture::from_environment().expect("verified fixture");
    let exact = fixture
        .scan_entry_bound(FixtureEntryBound::ExactTenThousand)
        .expect("exact entry-bound result");
    let over = fixture
        .scan_entry_bound(FixtureEntryBound::OverTenThousand)
        .expect("over entry-bound result");

    assert_eq!(exact.review.terminal, FfiScanTerminal::Completed);
    assert_eq!(exact.review.scanned_count, 10_000);
    assert_eq!(over.review.terminal, FfiScanTerminal::Partial);
    assert_eq!(over.review.scanned_count, 10_000);
    assert!(over
        .review
        .issue_reasons
        .contains(&FfiScanIssueReason::EntryBudgetExceeded));
    for metrics in [&exact.metrics, &over.metrics] {
        assert!(metrics.first_progress_millis < 250);
        assert!(metrics.scan_millis < 5_000);
        assert!(metrics.rss_growth_bytes <= 64 * 1024 * 1024);
        assert!(metrics.open_fd_delta <= 2);
    }
    assert!(fixture.public_debug_output_is_redacted(&exact.review));
    assert!(fixture.public_debug_output_is_redacted(&over.review));
}
