//! Compile-time authority for explicitly approved signed packages.
//!
//! Production contains no caller-extensible catalog and no environment/file
//! override. Adding a provider therefore requires a reviewed source change.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path};
use std::sync::atomic::AtomicBool;

use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use sha2::{Digest, Sha256};

use super::{UpdatableApp, UpdateExecOptions, UpdateFailureReason, UpdateOutcome, Updater};

const UPDATE_SPACE_HEADROOM: u64 = 64 * 1024 * 1024;
const MAX_ARCHIVE_ENTRIES: usize = 100_000;
const XATTR_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
const CODESIGN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ApprovedPackageContract {
    pub id: &'static str,
    pub url: &'static str,
    pub allowed_host: &'static str,
    pub maximum_bytes: u64,
    pub maximum_unpacked_bytes: u64,
    pub sha256: [u8; 32],
    pub signing_public_key: [u8; 32],
    pub signature: [u8; 64],
    pub archive_root: &'static str,
    pub bundle_id: &'static str,
    pub team_id: &'static str,
    pub publisher: &'static str,
    pub current_version: &'static str,
    pub target_version: &'static str,
    pub minimum_os: &'static str,
    pub downgrade_allowed: bool,
}

// No live production package is approved in this source revision. The
// provider stays fail-closed until catalog evidence is reviewed and committed.
const APPROVED_PACKAGES: &[ApprovedPackageContract] = &[];

pub(super) fn resolve_approved_package(id: &str) -> Option<&'static ApprovedPackageContract> {
    let production = APPROVED_PACKAGES.iter().find(|package| package.id == id);
    #[cfg(any(test, debug_assertions))]
    {
        production.or_else(|| {
            debug_fixture_catalog()
                .iter()
                .find(|package| package.id == id)
        })
    }
    #[cfg(not(any(test, debug_assertions)))]
    {
        production
    }
}

fn app_matches_contract(app: &UpdatableApp, contract: &ApprovedPackageContract) -> bool {
    app.bundle_id == contract.bundle_id
        && app.provider_identity.bundle_id == contract.bundle_id
        && app.provider_identity.team_id.as_deref() == Some(contract.team_id)
        && app.provider_identity.publisher.as_deref() == Some(contract.publisher)
        && app.provider_identity.designated_requirement.is_some()
        && app.current_version.as_deref() == Some(contract.current_version)
        && app.latest_version.as_deref() == Some(contract.target_version)
        && app.provider_identity.current_version.as_deref() == Some(contract.current_version)
        && app.provider_identity.target_version.as_deref() == Some(contract.target_version)
        && app.provider_identity.minimum_os.as_deref() == Some(contract.minimum_os)
        && app.provider_identity.downgrade_allowed == contract.downgrade_allowed
}

impl Updater {
    /// Discover updates from Emerald's compile-time approved package catalog.
    /// Invalid catalog entries or installed identities fail closed and never
    /// mint an executable capability.
    pub(super) fn check_approved_packages(&self) -> Vec<UpdatableApp> {
        #[cfg(any(test, debug_assertions))]
        let contracts: Vec<&ApprovedPackageContract> = APPROVED_PACKAGES
            .iter()
            .chain(debug_fixture_catalog())
            .collect();
        #[cfg(not(any(test, debug_assertions)))]
        let contracts: Vec<&ApprovedPackageContract> = APPROVED_PACKAGES.iter().collect();

        contracts
            .into_iter()
            .filter_map(|contract| {
                let archive_root = Path::new(contract.archive_root);
                if archive_root.parent() != Some(Path::new(""))
                    || archive_root.extension().and_then(|value| value.to_str()) != Some("app")
                    || (!contract.downgrade_allowed
                        && !super::sparkle::is_newer_version(
                            contract.current_version,
                            contract.target_version,
                        ))
                {
                    return None;
                }
                let name = archive_root.file_stem()?.to_str()?;
                let path = self.find_app_path(name)?;
                let current_version = self.read_bundle_version(&path)?;
                if current_version != contract.current_version
                    || self.read_bundle_id(&path).as_deref() != Some(contract.bundle_id)
                {
                    return None;
                }
                let mut provider_identity = self.capture_provider_identity(
                    &path,
                    contract.bundle_id,
                    Some(current_version.clone()),
                    Some(contract.target_version.to_string()),
                    Some(contract.minimum_os.to_string()),
                );
                provider_identity.downgrade_allowed = contract.downgrade_allowed;
                if provider_identity.team_id.as_deref() != Some(contract.team_id)
                    || provider_identity.publisher.as_deref() != Some(contract.publisher)
                {
                    return None;
                }
                Some(UpdatableApp {
                    name: name.to_string(),
                    bundle_id: contract.bundle_id.to_string(),
                    path,
                    current_version: Some(current_version),
                    latest_version: Some(contract.target_version.to_string()),
                    update_source: super::UpdateSource::ApprovedPackage,
                    provider_identity,
                    availability: super::UpdateAvailability::UpdateAvailable,
                    update_label: Some(contract.id.to_string()),
                })
            })
            .collect()
    }

    pub(super) fn update_approved_package(
        &self,
        app: &UpdatableApp,
        options: &UpdateExecOptions,
    ) -> (UpdateOutcome, String) {
        let Some(package_id) = app.update_label.as_deref() else {
            return (
                UpdateOutcome::Failed {
                    reason: UpdateFailureReason::InvalidProviderAuthority,
                },
                app.bundle_id.clone(),
            );
        };
        let Some(contract) = resolve_approved_package(package_id) else {
            return (
                UpdateOutcome::Failed {
                    reason: UpdateFailureReason::InvalidProviderAuthority,
                },
                app.bundle_id.clone(),
            );
        };
        if !app_matches_contract(app, contract) {
            return (
                UpdateOutcome::Failed {
                    reason: UpdateFailureReason::InvalidProviderIdentity,
                },
                contract.id.to_string(),
            );
        }
        if !contract.downgrade_allowed
            && !super::sparkle::is_newer_version(contract.current_version, contract.target_version)
        {
            return (
                UpdateOutcome::Failed {
                    reason: UpdateFailureReason::DowngradeRejected,
                },
                contract.id.to_string(),
            );
        }
        if !minimum_os_is_supported(contract.minimum_os) {
            return (
                UpdateOutcome::Failed {
                    reason: UpdateFailureReason::MinimumOsUnsupported,
                },
                contract.id.to_string(),
            );
        }
        if !self.provider_identity_matches_installed(app) {
            return (
                UpdateOutcome::Failed {
                    reason: UpdateFailureReason::InvalidProviderIdentity,
                },
                contract.id.to_string(),
            );
        }

        let outcome = self.download_and_install_approved_package(app, contract, options);
        (outcome, contract.id.to_string())
    }

    fn download_and_install_approved_package(
        &self,
        app: &UpdatableApp,
        contract: &ApprovedPackageContract,
        options: &UpdateExecOptions,
    ) -> UpdateOutcome {
        let Some(parent) = app.path.parent() else {
            return failed(UpdateFailureReason::InvalidProviderIdentity);
        };
        let workspace = match tempfile::Builder::new()
            .prefix(".emerald-approved-update-")
            .tempdir_in(parent)
        {
            Ok(workspace) => workspace,
            Err(_) => return failed(UpdateFailureReason::InstallFailed),
        };
        if fs::set_permissions(workspace.path(), fs::Permissions::from_mode(0o700)).is_err() {
            return failed(UpdateFailureReason::InstallFailed);
        }
        let archive = workspace.path().join("payload.zip");
        let local_cancel = AtomicBool::new(false);
        let cancel = options.cancel.as_deref().unwrap_or(&local_cancel);
        let required = contract
            .maximum_bytes
            .saturating_add(contract.maximum_unpacked_bytes)
            .saturating_add(UPDATE_SPACE_HEADROOM);
        if super::sparkle_download::ensure_available_space(parent, required).is_err() {
            return failed(UpdateFailureReason::InsufficientDiskSpace);
        }
        match super::sparkle_download::download_approved_package(
            contract.url,
            contract.allowed_host,
            contract.maximum_bytes,
            &contract.sha256,
            &archive,
            cancel,
        ) {
            Ok(_) => {}
            Err(super::sparkle_download::SparkleDownloadError::Cancelled) => {
                return UpdateOutcome::Skipped {
                    reason: super::UpdateSkipReason::Cancelled,
                };
            }
            Err(super::sparkle_download::SparkleDownloadError::InsufficientSpace) => {
                return failed(UpdateFailureReason::InsufficientDiskSpace);
            }
            Err(super::sparkle_download::SparkleDownloadError::LengthExceeded { .. }) => {
                return failed(UpdateFailureReason::PayloadTooLarge);
            }
            Err(super::sparkle_download::SparkleDownloadError::HashMismatch) => {
                return failed(UpdateFailureReason::HashMismatch);
            }
            Err(_) => return failed(UpdateFailureReason::DownloadRejected),
        }
        self.install_approved_package_archive(app, contract, &archive, options)
    }

    fn install_approved_package_archive(
        &self,
        app: &UpdatableApp,
        contract: &ApprovedPackageContract,
        archive: &Path,
        options: &UpdateExecOptions,
    ) -> UpdateOutcome {
        if !app_matches_contract(app, contract) || !self.provider_identity_matches_installed(app) {
            return failed(UpdateFailureReason::InvalidProviderIdentity);
        }
        if options
            .cancel
            .as_ref()
            .is_some_and(|cancel| cancel.load(std::sync::atomic::Ordering::Acquire))
        {
            return UpdateOutcome::Skipped {
                reason: super::UpdateSkipReason::Cancelled,
            };
        }
        let Some(parent) = app.path.parent() else {
            return failed(UpdateFailureReason::InvalidProviderIdentity);
        };
        let required = contract
            .maximum_bytes
            .saturating_add(contract.maximum_unpacked_bytes)
            .saturating_add(UPDATE_SPACE_HEADROOM);
        if super::sparkle_download::ensure_available_space(parent, required).is_err() {
            return failed(UpdateFailureReason::InsufficientDiskSpace);
        }
        if !archive_hash_matches(archive, &contract.sha256) {
            return failed(UpdateFailureReason::HashMismatch);
        }
        if !archive_signature_matches(
            archive,
            &contract.signing_public_key,
            &contract.signature,
            contract.maximum_bytes,
        ) {
            return failed(UpdateFailureReason::SignatureInvalid);
        }

        let authority = crate::cleaner::MutationAuthority::new();
        let scope = match crate::cleaner::MutationScope::confined_to(parent) {
            Ok(scope) => scope,
            Err(_) => return failed(UpdateFailureReason::InvalidProviderIdentity),
        };
        let original_tree = match crate::cleaner::TransformTreeIdentity::capture(&app.path) {
            Ok(tree) => tree,
            Err(_) => return failed(UpdateFailureReason::InvalidProviderIdentity),
        };
        let original =
            match crate::cleaner::MutationCandidate::from_path(&app.path).and_then(|candidate| {
                authority.prepare(
                    &[candidate],
                    crate::cleaner::MutationOperation::PermanentDelete,
                    scope.clone(),
                )
            }) {
                Ok(plan) => plan,
                Err(_) => return failed(UpdateFailureReason::InvalidProviderIdentity),
            };

        let stage = match tempfile::Builder::new()
            .prefix(".emerald-update-stage-")
            .suffix(".app")
            .tempdir_in(parent)
        {
            Ok(stage) => stage,
            Err(_) => return failed(UpdateFailureReason::InstallFailed),
        };
        if fs::set_permissions(stage.path(), fs::Permissions::from_mode(0o700)).is_err() {
            return failed(UpdateFailureReason::InstallFailed);
        }
        if extract_approved_zip(
            archive,
            stage.path(),
            contract.archive_root,
            contract.maximum_unpacked_bytes,
        )
        .is_err()
        {
            return failed(UpdateFailureReason::ExtractionUnsafe);
        }
        if !self.apply_quarantine(stage.path()) {
            return failed(UpdateFailureReason::InstallFailed);
        }
        if !self.signed_bundle_matches_contract(stage.path(), contract, contract.target_version) {
            return failed(UpdateFailureReason::SignatureInvalid);
        }
        let staged_tree =
            match crate::cleaner::TransformTreeIdentity::capture_without_links(stage.path()) {
                Ok(tree) => tree,
                Err(_) => return failed(UpdateFailureReason::ExtractionUnsafe),
            };
        let exchange = match authority.prepare_transform_exchange_for_original(
            stage.path(),
            &app.path,
            &original,
            &original_tree,
            &staged_tree,
            scope.clone(),
        ) {
            Ok(exchange) => exchange,
            Err(_) => return failed(UpdateFailureReason::InvalidProviderIdentity),
        };
        let staged_path = stage.keep();
        let receipt = match authority.execute_transform_exchange(exchange) {
            Ok(receipt) => receipt,
            Err(error) => {
                let policy = exchange_failure_policy(&error);
                if !policy.retain_stage {
                    let _ = authority.discard_transform_stage_if_exact(
                        &staged_path,
                        &staged_tree,
                        &scope,
                    );
                }
                return failed(policy.reason);
            }
        };

        if !self.signed_bundle_matches_contract(&app.path, contract, contract.target_version) {
            return match authority.restore_transform_exchange(receipt) {
                Ok(()) => failed(UpdateFailureReason::SignatureInvalid),
                Err(_) => failed(UpdateFailureReason::RollbackFailed),
            };
        }
        match authority.finalize_transform_exchange(receipt) {
            Ok(()) => UpdateOutcome::Success,
            Err(_) => failed(UpdateFailureReason::RollbackFailed),
        }
    }

    fn apply_quarantine(&self, app: &Path) -> bool {
        let Some(path) = app.to_str() else {
            return false;
        };
        self.runner
            .run_with_timeout(
                "/usr/bin/xattr",
                &[
                    "-rw",
                    "com.apple.quarantine",
                    "0081;00000000;EmeraldCore;",
                    path,
                ],
                XATTR_TIMEOUT,
            )
            .is_ok_and(|output| output.success)
    }

    fn signed_bundle_matches_contract(
        &self,
        app_path: &Path,
        contract: &ApprovedPackageContract,
        version: &str,
    ) -> bool {
        if self.read_bundle_id(app_path).as_deref() != Some(contract.bundle_id)
            || self.read_bundle_version(app_path).as_deref() != Some(version)
        {
            return false;
        }
        let Some(path) = app_path.to_str() else {
            return false;
        };
        let verified = self.runner.run_with_timeout(
            "/usr/bin/codesign",
            &["--verify", "--deep", "--strict", path],
            CODESIGN_TIMEOUT,
        );
        if !verified.is_ok_and(|output| output.success) {
            return false;
        }
        let identity = self.capture_provider_identity(
            app_path,
            contract.bundle_id,
            Some(version.to_string()),
            Some(contract.target_version.to_string()),
            Some(contract.minimum_os.to_string()),
        );
        identity.team_id.as_deref() == Some(contract.team_id)
            && identity.publisher.as_deref() == Some(contract.publisher)
            && identity.designated_requirement.is_some()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ExchangeFailurePolicy {
    reason: UpdateFailureReason,
    retain_stage: bool,
}

fn exchange_failure_policy(error: &crate::cleaner::CleanError) -> ExchangeFailurePolicy {
    if matches!(
        error,
        crate::cleaner::CleanError::DestinationConflict { .. }
            | crate::cleaner::CleanError::RecoveryRequired
    ) {
        ExchangeFailurePolicy {
            reason: UpdateFailureReason::RollbackFailed,
            retain_stage: true,
        }
    } else {
        ExchangeFailurePolicy {
            reason: UpdateFailureReason::InstallFailed,
            retain_stage: false,
        }
    }
}

fn failed(reason: UpdateFailureReason) -> UpdateOutcome {
    UpdateOutcome::Failed { reason }
}

fn minimum_os_is_supported(minimum: &str) -> bool {
    sysinfo::System::os_version()
        .filter(|current| !current.trim().is_empty())
        .is_some_and(|current| {
            current == minimum || super::sparkle::is_newer_version(minimum, &current)
        })
}

fn archive_hash_matches(path: &Path, expected: &[u8; 32]) -> bool {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(_) => return false,
    };
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 8192];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => hasher.update(&buffer[..read]),
            Err(_) => return false,
        }
    }
    hasher.finalize().as_slice() == expected
}

fn archive_signature_matches(
    path: &Path,
    public_key: &[u8; 32],
    signature: &[u8; 64],
    maximum_bytes: u64,
) -> bool {
    let mut bytes = Vec::new();
    let Ok(file) = File::open(path) else {
        return false;
    };
    if file
        .take(maximum_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > maximum_bytes
    {
        return false;
    }
    let Ok(key) = VerifyingKey::from_bytes(public_key) else {
        return false;
    };
    key.verify(&bytes, &Signature::from_bytes(signature))
        .is_ok()
}

fn extract_approved_zip(
    archive: &Path,
    stage: &Path,
    archive_root: &str,
    maximum_unpacked_bytes: u64,
) -> Result<(), ()> {
    if archive_root.is_empty() || archive_root.contains('/') || !archive_root.ends_with(".app") {
        return Err(());
    }
    let file = File::open(archive).map_err(|_| ())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|_| ())?;
    if zip.is_empty() || zip.len() > MAX_ARCHIVE_ENTRIES {
        return Err(());
    }
    let root = Path::new(archive_root);
    let mut unpacked = 0_u64;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).map_err(|_| ())?;
        // zip 9 `enclosed_name` strips roots and folds `..`/`\`, so it only gates; the raw name decides.
        entry.enclosed_name().ok_or(())?;
        let name = entry.name().map_err(|_| ())?;
        if name.contains('\\') {
            return Err(());
        }
        let enclosed = Path::new(name.as_ref()).to_path_buf();
        if enclosed
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
        {
            return Err(());
        }
        let relative = enclosed.strip_prefix(root).map_err(|_| ())?;
        if relative.as_os_str().is_empty() {
            if !entry.is_dir() {
                return Err(());
            }
            continue;
        }
        if let Some(mode) = entry.unix_mode() {
            let file_type = mode & u32::from(libc::S_IFMT);
            if entry.is_dir() {
                if file_type != 0 && file_type != u32::from(libc::S_IFDIR) {
                    return Err(());
                }
            } else if file_type != 0 && file_type != u32::from(libc::S_IFREG) {
                return Err(());
            }
        }
        let destination = stage.join(relative);
        if entry.is_dir() {
            create_private_directories(stage, &destination)?;
            continue;
        }
        let declared_size = entry.size();
        unpacked = unpacked.checked_add(declared_size).ok_or(())?;
        if unpacked > maximum_unpacked_bytes {
            return Err(());
        }
        let parent = destination.parent().ok_or(())?;
        create_private_directories(stage, parent)?;
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&destination)
            .map_err(|_| ())?;
        let copied = std::io::copy(
            &mut entry.by_ref().take(declared_size.saturating_add(1)),
            &mut output,
        )
        .map_err(|_| ())?;
        if copied != declared_size {
            return Err(());
        }
        output.flush().map_err(|_| ())?;
        let mode = entry.unix_mode().unwrap_or(0o644) & 0o777;
        fs::set_permissions(&destination, fs::Permissions::from_mode(mode)).map_err(|_| ())?;
    }
    Ok(())
}

fn create_private_directories(root: &Path, destination: &Path) -> Result<(), ()> {
    let relative = destination.strip_prefix(root).map_err(|_| ())?;
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err(());
        };
        current.push(name);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            Ok(_) => return Err(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&current).map_err(|_| ())?;
                fs::set_permissions(&current, fs::Permissions::from_mode(0o700)).map_err(|_| ())?;
            }
            Err(_) => return Err(()),
        }
    }
    Ok(())
}

#[cfg(any(test, debug_assertions))]
fn debug_fixture_catalog() -> &'static [ApprovedPackageContract] {
    const FIXTURES: &[ApprovedPackageContract] = &[ApprovedPackageContract {
        id: "fixture-approved-package",
        url: "https://fixtures.invalid/Fixture.app.zip",
        allowed_host: "fixtures.invalid",
        maximum_bytes: 16 * 1024 * 1024,
        maximum_unpacked_bytes: 64 * 1024 * 1024,
        sha256: [0x11; 32],
        signing_public_key: [0x22; 32],
        signature: [0x33; 64],
        archive_root: "Fixture.app",
        bundle_id: "com.emerald.fixture.approved-package",
        team_id: "EMERALDFIX",
        publisher: "Emerald Deterministic Fixture",
        current_version: "1.0",
        target_version: "2.0",
        minimum_os: "14.0",
        downgrade_allowed: false,
    }];
    FIXTURES
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::command_runner::mock::MockRunner;
    use ed25519_dalek::{Signer, SigningKey};
    use sha2::{Digest, Sha256};
    use std::io::Write;
    use std::path::PathBuf;
    use std::sync::Arc;

    #[test]
    fn approved_package_contract_has_no_caller_selected_authority() {
        let package = debug_fixture_catalog().first().expect("debug fixture");
        assert_eq!(package.id, "fixture-approved-package");
        assert!(package.url.starts_with("https://"));
        assert_eq!(package.allowed_host, "fixtures.invalid");
        assert_eq!(package.sha256.len(), 32);
        assert_eq!(package.signing_public_key.len(), 32);
        assert_eq!(package.signature.len(), 64);
        assert!(package.maximum_unpacked_bytes >= package.maximum_bytes);
        assert!(!package.bundle_id.is_empty());
        assert!(!package.team_id.is_empty());
        assert!(!package.minimum_os.is_empty());
        assert!(!package.downgrade_allowed);
        assert!(resolve_approved_package("caller-selected").is_none());
    }

    #[test]
    fn approved_package_execution_binds_the_complete_catalog_identity() {
        let updater = Updater::with_runner(Arc::new(MockRunner::new()));
        let app = UpdatableApp {
            name: "Fixture".into(),
            bundle_id: "com.emerald.fixture.approved-package".into(),
            path: PathBuf::from("/Applications/Fixture.app"),
            current_version: Some("9.9".into()),
            latest_version: Some("2.0".into()),
            update_source: super::super::UpdateSource::ApprovedPackage,
            provider_identity: super::super::ProviderIdentity {
                bundle_id: "com.emerald.fixture.approved-package".into(),
                team_id: Some("EMERALDFIX".into()),
                publisher: Some("Emerald Deterministic Fixture".into()),
                designated_requirement: Some(
                    "identifier \"com.emerald.fixture.approved-package\" and anchor apple generic and certificate leaf[subject.OU] = EMERALDFIX".into(),
                ),
                current_version: Some("9.9".into()),
                target_version: Some("2.0".into()),
                minimum_os: Some("14.0".into()),
                downgrade_allowed: false,
            },
            availability: super::super::UpdateAvailability::UpdateAvailable,
            update_label: Some("fixture-approved-package".into()),
        };

        let (outcome, _) = updater.update_approved_package(
            &app,
            &UpdateExecOptions {
                skip_if_running: false,
                cancel: None,
            },
        );

        assert_eq!(
            outcome,
            UpdateOutcome::Failed {
                reason: UpdateFailureReason::InvalidProviderIdentity
            }
        );
    }

    #[test]
    fn custom_exchange_conflict_is_rollback_failed_and_retains_recovery_stage() {
        let error = crate::cleaner::CleanError::DestinationConflict {
            path: "/redacted/destination".into(),
            reason: "post-exchange identity mismatch".into(),
        };

        let policy = exchange_failure_policy(&error);

        assert_eq!(policy.reason, UpdateFailureReason::RollbackFailed);
        assert!(policy.retain_stage);
    }

    #[test]
    fn approved_package_discovery_binds_fixed_catalog_and_signed_installed_identity() {
        let temp = tempfile::tempdir().unwrap();
        let applications = temp.path().join("Applications");
        let target = applications.join("Fixture.app");
        std::fs::create_dir_all(target.join("Contents")).unwrap();
        std::fs::write(
            target.join("Contents/Info.plist"),
            plist("com.emerald.fixture.approved-package", "1.0"),
        )
        .unwrap();

        let mock = MockRunner::new();
        mock.expect(|program, args| {
            program == "/usr/bin/codesign"
                && args.starts_with(&["--verify", "--strict", "--verbose=4"])
        })
        .times(1)
        .returns_ok("");
        mock.expect(|program, args| program == "/usr/bin/codesign" && args.starts_with(&["-dvv", "-r-"]))
            .times(1)
            .returns(|_, _| {
                Ok(crate::utils::CommandOutput {
                    status_code: Some(0),
                    success: true,
                    stdout: Vec::new(),
                    stderr: b"Identifier=com.emerald.fixture.approved-package\nTeamIdentifier=EMERALDFIX\nAuthority=Emerald Deterministic Fixture\ndesignated => identifier \"com.emerald.fixture.approved-package\" and anchor apple generic and certificate leaf[subject.OU] = EMERALDFIX\n".to_vec(),
                })
            });
        let mock = Arc::new(mock);
        let mut updater = Updater::with_runner(mock.clone());
        updater.applications_dir = applications;
        updater.home_dir = temp.path().join("home");

        let apps = updater.check_approved_packages();

        assert_eq!(apps.len(), 1);
        let app = &apps[0];
        assert_eq!(app.path, target);
        assert_eq!(
            app.update_label.as_deref(),
            Some("fixture-approved-package")
        );
        assert_eq!(app.provider_identity.team_id.as_deref(), Some("EMERALDFIX"));
        assert_eq!(
            app.provider_identity.publisher.as_deref(),
            Some("Emerald Deterministic Fixture")
        );
        assert_eq!(
            app.provider_identity.current_version.as_deref(),
            Some("1.0")
        );
        assert_eq!(app.provider_identity.target_version.as_deref(), Some("2.0"));
        assert_eq!(app.provider_identity.minimum_os.as_deref(), Some("14.0"));
        mock.verify_all_consumed();
    }

    #[test]
    fn signed_custom_zip_uses_verified_object_bound_exchange() {
        let temp = tempfile::tempdir().unwrap();
        let (target, archive, contract) = signed_fixture(&temp);
        let app = app_for_contract(&contract, target.clone());

        let mock = MockRunner::new();
        mock.expect(|program, _| program == "/usr/bin/codesign")
            .times(8)
            .returns(|_, args| {
                if args.starts_with(&["-dvv", "-r-"]) {
                    Ok(crate::utils::CommandOutput {
                        status_code: Some(0),
                        success: true,
                        stdout: Vec::new(),
                        stderr: b"Identifier=com.example.fixture\nTeamIdentifier=EXAMPLETEAM\nAuthority=Developer ID Application: Example\ndesignated => identifier \"com.example.fixture\" and anchor apple generic and certificate leaf[subject.OU] = EXAMPLETEAM\n".to_vec(),
                    })
                } else {
                    Ok(crate::utils::CommandOutput {
                        status_code: Some(0),
                        success: true,
                        stdout: Vec::new(),
                        stderr: Vec::new(),
                    })
                }
            });
        mock.expect(|program, _| program == "/usr/bin/xattr")
            .times(1)
            .returns_ok("");
        let mock = Arc::new(mock);
        let updater = Updater::with_runner(mock.clone());

        let outcome = updater.install_approved_package_archive(
            &app,
            &contract,
            &archive,
            &UpdateExecOptions {
                skip_if_running: false,
                cancel: None,
            },
        );

        assert_eq!(outcome, UpdateOutcome::Success);
        assert_eq!(
            std::fs::read(target.join("Contents/marker")).unwrap(),
            b"new"
        );
        assert_eq!(updater.read_bundle_version(&target).as_deref(), Some("2.0"));
        mock.verify_all_consumed();
    }

    #[test]
    fn signed_custom_zip_rolls_back_when_committed_signature_revalidation_fails() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let temp = tempfile::tempdir().unwrap();
        let (target, archive, contract) = signed_fixture(&temp);
        let app = app_for_contract(&contract, target.clone());
        let verify_calls = Arc::new(AtomicUsize::new(0));

        let mock = MockRunner::new();
        let verify_calls_for_mock = verify_calls.clone();
        mock.expect(|program, _| program == "/usr/bin/codesign")
            .times(6)
            .returns(move |_, args| {
                if args.starts_with(&["-dvv", "-r-"]) {
                    return Ok(signed_identity_output());
                }
                let deep_verify = args.starts_with(&["--verify", "--deep", "--strict"]);
                let call = if deep_verify {
                    verify_calls_for_mock.fetch_add(1, Ordering::SeqCst)
                } else {
                    0
                };
                Ok(crate::utils::CommandOutput {
                    status_code: Some(if !deep_verify || call == 0 { 0 } else { 1 }),
                    success: !deep_verify || call == 0,
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                })
            });
        mock.expect(|program, _| program == "/usr/bin/xattr")
            .times(1)
            .returns_ok("");
        let mock = Arc::new(mock);
        let updater = Updater::with_runner(mock.clone());

        let outcome = updater.install_approved_package_archive(
            &app,
            &contract,
            &archive,
            &UpdateExecOptions {
                skip_if_running: false,
                cancel: None,
            },
        );

        assert_eq!(
            outcome,
            UpdateOutcome::Failed {
                reason: UpdateFailureReason::SignatureInvalid
            }
        );
        assert_eq!(
            std::fs::read(target.join("Contents/marker")).unwrap(),
            b"old"
        );
        assert_eq!(updater.read_bundle_version(&target).as_deref(), Some("1.0"));
        mock.verify_all_consumed();
    }

    #[test]
    fn approved_zip_extraction_rejects_traversal_and_symlink_entries() {
        let temp = tempfile::tempdir().unwrap();
        let traversal = temp.path().join("traversal.zip");
        let file = std::fs::File::create(&traversal).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default().unix_permissions(0o644);
        zip.start_file("../escaped", options).unwrap();
        zip.write_all(b"escape").unwrap();
        zip.finish().unwrap();
        let traversal_stage = temp.path().join("traversal-stage.app");
        std::fs::create_dir(&traversal_stage).unwrap();

        assert!(extract_approved_zip(&traversal, &traversal_stage, "Fixture.app", 1024).is_err());
        assert!(!temp.path().join("escaped").exists());

        let symlink = temp.path().join("symlink.zip");
        let file = std::fs::File::create(&symlink).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        zip.add_directory("Fixture.app/", options).unwrap();
        zip.add_directory("Fixture.app/Contents/", options).unwrap();
        zip.add_symlink("Fixture.app/Contents/link", "/etc/passwd", options)
            .unwrap();
        zip.finish().unwrap();
        let symlink_stage = temp.path().join("symlink-stage.app");
        std::fs::create_dir(&symlink_stage).unwrap();

        assert!(extract_approved_zip(&symlink, &symlink_stage, "Fixture.app", 1024).is_err());
        assert!(!symlink_stage.join("Contents/link").exists());
    }

    fn write_zip(
        temp: &tempfile::TempDir,
        label: &str,
        entries: &[(&str, zip::write::SimpleFileOptions, &[u8])],
    ) -> PathBuf {
        let archive = temp.path().join(format!("{label}.zip"));
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
        for (name, options, bytes) in entries {
            if name.ends_with('/') {
                zip.add_directory(*name, *options).unwrap();
            } else {
                zip.start_file(*name, *options).unwrap();
                zip.write_all(bytes).unwrap();
            }
        }
        zip.finish().unwrap();
        archive
    }

    fn extract_into_fresh_stage(
        temp: &tempfile::TempDir,
        archive: &Path,
        maximum_unpacked_bytes: u64,
    ) -> (PathBuf, Result<(), ()>) {
        let stage = temp.path().join(format!(
            "{}-stage.app",
            archive.file_stem().unwrap().to_string_lossy()
        ));
        std::fs::create_dir(&stage).unwrap();
        let result = extract_approved_zip(archive, &stage, "Fixture.app", maximum_unpacked_bytes);
        (stage, result)
    }

    #[test]
    fn approved_zip_extraction_accepts_deflate_and_zip64_regular_entries() {
        let temp = tempfile::tempdir().unwrap();
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .unix_permissions(0o644);
        let body = b"deflated payload ".repeat(64);
        for (label, options) in [("deflate", options), ("zip64", options.large_file(true))] {
            let archive = write_zip(
                &temp,
                label,
                &[
                    ("Fixture.app/", options, b""),
                    ("Fixture.app/Contents/", options, b""),
                    ("Fixture.app/Contents/marker", options, &body),
                ],
            );
            let (stage, result) = extract_into_fresh_stage(&temp, &archive, 4096);
            assert!(result.is_ok(), "{label}");
            let marker = stage.join("Contents/marker");
            assert_eq!(std::fs::read(&marker).unwrap(), body, "{label}");
            let mode = std::fs::metadata(&marker).unwrap().permissions().mode();
            assert_eq!(mode & 0o7777, 0o644, "{label}");
        }
    }

    #[test]
    fn approved_zip_extraction_rejects_names_the_library_would_normalize() {
        // zip 9 `enclosed_name` strips roots and folds `..`/`\`; the raw name must still fail.
        let temp = tempfile::tempdir().unwrap();
        let options = zip::write::SimpleFileOptions::default().unix_permissions(0o644);
        for (label, name) in [
            ("absolute", "/Fixture.app/Contents/marker"),
            ("folded-parent", "Fixture.app/Contents/../Contents/marker"),
            (
                "parent-reenters-root",
                "Fixture.app/../Fixture.app/Contents/marker",
            ),
            ("backslash", "Fixture.app\\Contents\\marker"),
            ("leading-curdir", "./Fixture.app/Contents/marker"),
            ("outside-root", "Other.app/Contents/marker"),
        ] {
            let archive = write_zip(&temp, label, &[(name, options, b"x")]);
            let (stage, result) = extract_into_fresh_stage(&temp, &archive, 1024);
            assert!(result.is_err(), "{label} must be rejected");
            assert!(!stage.join("Contents/marker").exists(), "{label}");
        }
        assert!(!temp.path().join("Contents").exists());
    }

    #[test]
    fn approved_zip_extraction_rejects_special_files_and_strips_setuid() {
        let temp = tempfile::tempdir().unwrap();
        let fifo = zip::write::SimpleFileOptions::default()
            .external_attributes((u32::from(libc::S_IFIFO) | 0o644) << 16);
        let archive = write_zip(&temp, "fifo", &[("Fixture.app/Contents/pipe", fifo, b"")]);
        let (stage, result) = extract_into_fresh_stage(&temp, &archive, 1024);
        assert!(result.is_err());
        assert!(!stage.join("Contents/pipe").exists());

        let setuid = zip::write::SimpleFileOptions::default()
            .external_attributes((u32::from(libc::S_IFREG) | 0o6755) << 16);
        let archive = write_zip(
            &temp,
            "setuid",
            &[("Fixture.app/Contents/tool", setuid, b"x")],
        );
        let (stage, result) = extract_into_fresh_stage(&temp, &archive, 1024);
        assert!(result.is_ok());
        let mode = std::fs::metadata(stage.join("Contents/tool"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o7777, 0o755);
    }

    #[test]
    fn approved_zip_extraction_rejects_size_count_conflict_and_corruption() {
        let temp = tempfile::tempdir().unwrap();
        let options = zip::write::SimpleFileOptions::default().unix_permissions(0o644);

        let oversized = write_zip(
            &temp,
            "oversized",
            &[
                ("Fixture.app/a", options, &[7; 600]),
                ("Fixture.app/b", options, &[7; 600]),
            ],
        );
        let (stage, result) = extract_into_fresh_stage(&temp, &oversized, 1000);
        assert!(result.is_err());
        assert!(!stage.join("b").exists());

        let conflict = write_zip(
            &temp,
            "conflict",
            &[
                ("Fixture.app/Contents", options, b"file"),
                ("Fixture.app/Contents/marker", options, b"x"),
            ],
        );
        assert!(extract_into_fresh_stage(&temp, &conflict, 1024).1.is_err());

        let root_file = write_zip(&temp, "root-file", &[("Fixture.app", options, b"x")]);
        assert!(extract_into_fresh_stage(&temp, &root_file, 1024).1.is_err());

        let empty = write_zip(&temp, "empty", &[]);
        assert!(extract_into_fresh_stage(&temp, &empty, 1024).1.is_err());

        let names: Vec<String> = (0..=MAX_ARCHIVE_ENTRIES)
            .map(|i| format!("Fixture.app/{i}"))
            .collect();
        let entries: Vec<_> = names
            .iter()
            .map(|name| (name.as_str(), options, &b""[..]))
            .collect();
        let crowded = write_zip(&temp, "crowded", &entries);
        let (stage, result) = extract_into_fresh_stage(&temp, &crowded, u64::MAX);
        assert!(result.is_err());
        assert!(!stage.join("0").exists());

        let valid = write_zip(
            &temp,
            "valid",
            &[("Fixture.app/marker", options, b"payload")],
        );
        let bytes = std::fs::read(&valid).unwrap();
        let truncated = temp.path().join("truncated.zip");
        std::fs::write(&truncated, &bytes[..bytes.len() - 10]).unwrap();
        assert!(extract_into_fresh_stage(&temp, &truncated, 1024).1.is_err());
        let garbage = temp.path().join("garbage.zip");
        std::fs::write(&garbage, b"not a zip archive at all").unwrap();
        assert!(extract_into_fresh_stage(&temp, &garbage, 1024).1.is_err());
    }

    fn signed_fixture(temp: &tempfile::TempDir) -> (PathBuf, PathBuf, ApprovedPackageContract) {
        let target = temp.path().join("Fixture.app");
        std::fs::create_dir_all(target.join("Contents")).unwrap();
        std::fs::write(
            target.join("Contents/Info.plist"),
            plist("com.example.fixture", "1.0"),
        )
        .unwrap();
        std::fs::write(target.join("Contents/marker"), b"old").unwrap();

        let archive = temp.path().join("fixture.zip");
        let file = std::fs::File::create(&archive).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default().unix_permissions(0o644);
        zip.add_directory("Fixture.app/", options).unwrap();
        zip.add_directory("Fixture.app/Contents/", options).unwrap();
        zip.start_file("Fixture.app/Contents/Info.plist", options)
            .unwrap();
        zip.write_all(plist("com.example.fixture", "2.0").as_bytes())
            .unwrap();
        zip.start_file("Fixture.app/Contents/marker", options)
            .unwrap();
        zip.write_all(b"new").unwrap();
        zip.finish().unwrap();

        let bytes = std::fs::read(&archive).unwrap();
        let signing_key = SigningKey::from_bytes(&[0x42; 32]);
        let contract = ApprovedPackageContract {
            id: "fixture-v2",
            url: "https://updates.example.test/Fixture.app.zip",
            allowed_host: "updates.example.test",
            maximum_bytes: 1024 * 1024,
            maximum_unpacked_bytes: 4 * 1024 * 1024,
            sha256: Sha256::digest(&bytes).into(),
            signing_public_key: signing_key.verifying_key().to_bytes(),
            signature: signing_key.sign(&bytes).to_bytes(),
            archive_root: "Fixture.app",
            bundle_id: "com.example.fixture",
            team_id: "EXAMPLETEAM",
            publisher: "Developer ID Application: Example",
            current_version: "1.0",
            target_version: "2.0",
            minimum_os: "0.0",
            downgrade_allowed: false,
        };
        (target, archive, contract)
    }

    fn signed_identity_output() -> crate::utils::CommandOutput {
        crate::utils::CommandOutput {
            status_code: Some(0),
            success: true,
            stdout: Vec::new(),
            stderr: b"Identifier=com.example.fixture\nTeamIdentifier=EXAMPLETEAM\nAuthority=Developer ID Application: Example\ndesignated => identifier \"com.example.fixture\" and anchor apple generic and certificate leaf[subject.OU] = EXAMPLETEAM\n".to_vec(),
        }
    }

    fn plist(bundle_id: &str, version: &str) -> String {
        format!(
            "<plist><dict><key>CFBundleIdentifier</key><string>{bundle_id}</string>\
             <key>CFBundleShortVersionString</key><string>{version}</string></dict></plist>"
        )
    }

    fn app_for_contract(contract: &ApprovedPackageContract, path: PathBuf) -> UpdatableApp {
        UpdatableApp {
            name: "Fixture".into(),
            bundle_id: contract.bundle_id.into(),
            path,
            current_version: Some(contract.current_version.into()),
            latest_version: Some(contract.target_version.into()),
            update_source: super::super::UpdateSource::ApprovedPackage,
            provider_identity: super::super::ProviderIdentity {
                bundle_id: contract.bundle_id.into(),
                team_id: Some(contract.team_id.into()),
                publisher: Some(contract.publisher.into()),
                designated_requirement: Some(format!(
                    "identifier \"{}\" and anchor apple generic and certificate leaf[subject.OU] = {}",
                    contract.bundle_id, contract.team_id
                )),
                current_version: Some(contract.current_version.into()),
                target_version: Some(contract.target_version.into()),
                minimum_os: Some(contract.minimum_os.into()),
                downgrade_allowed: contract.downgrade_allowed,
            },
            availability: super::super::UpdateAvailability::UpdateAvailable,
            update_label: Some(contract.id.into()),
        }
    }
}
