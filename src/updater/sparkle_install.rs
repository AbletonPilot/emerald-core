//! Sparkle install orchestrator — composes the Sparkle primitives
//! into a single `archive → verify → extract → swap → quarantine-strip
//! → commit` pipeline with automatic rollback on any failure.
//!
//! This module does not fetch the archive itself. The caller is expected
//! to have already produced `archive_path` (typically via
//! [`super::sparkle_download::download_enclosure`]). Keeping the download
//! out of the orchestrator lets unit tests exercise the full pipeline
//! without a network and without re-implementing ureq fakes.
//!
//! ## Flow
//!
//! 1. Read `archive_path` and call [`super::sparkle_verify::verify_ed_signature`].
//!    Any failure here aborts **before** any filesystem mutation.
//! 2. Extract via [`super::sparkle_extract::extract_dmg`] or
//!    [`super::sparkle_extract::extract_zip`] — yields `<staging>/<App>.app`.
//!    Extraction failure also aborts before filesystem mutation of the
//!    target.
//! 3. [`super::sparkle_pipeline::move_to_backup`] vacates the target path.
//! 4. [`super::sparkle_pipeline::install_replacement`] moves the staged
//!    `.app` into the target. Failure → auto-restore from backup.
//! 5. [`super::sparkle_pipeline::strip_quarantine`] removes
//!    `com.apple.quarantine`. Failure → auto-restore from backup.
//! 6. Commit the backup handle, dropping the saved bytes.
//!
//! Rollback semantics: on any failure between steps 3–5, the pipeline
//! calls `BackupHandle::restore`. If *that* also fails, the combined
//! error is surfaced as [`SparkleInstallPipelineError::RollbackAlsoFailed`]
//! so operators can diagnose a corrupt install manually.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use thiserror::Error;

use crate::utils::CommandRunner;

use super::sparkle_extract::{extract_dmg, extract_zip, SparkleExtractError};
use super::sparkle_pipeline::{
    install_replacement, move_to_backup, strip_quarantine, SparkleInstallError,
};
use super::sparkle_verify::{verify_ed_signature, SparkleVerifyError};

/// Archive format of the Sparkle enclosure.
///
/// Sparkle feeds advertise either `application/x-apple-diskimage` (DMG) or
/// a ZIP variant. The caller derives this from the enclosure's MIME type
/// or URL extension and passes it to the orchestrator so the right
/// extractor runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    Dmg,
    Zip,
}

/// Paths the orchestrator uses for intermediate state.
///
/// All three directories are created if missing. The caller is expected to
/// place them inside a scratch/temp location (e.g. `tempfile::TempDir`) —
/// the orchestrator does not delete them on success; it only commits or
/// restores the backup.
#[derive(Debug, Clone)]
pub struct SparkleWorkspace {
    /// Where to mount DMGs. Unused for ZIP installs (the orchestrator
    /// won't touch it).
    pub mount_point: PathBuf,
    /// Where extractors stage the discovered `.app` bundle.
    pub staging_dir: PathBuf,
    /// Where the pre-swap backup of the existing target bundle lives
    /// until `commit` or `restore`.
    pub backup_root: PathBuf,
}

/// Typed union of every failure mode in the pipeline.
///
/// Each primitive's error is preserved via `#[from]` so operators can
/// pattern-match the specific step that failed.
#[derive(Debug, Error)]
pub enum SparkleInstallPipelineError {
    /// Archive file could not be read before signature verification.
    #[error("failed to read archive: {0}")]
    ReadArchive(std::io::Error),

    /// Ed25519 verification rejected the archive.
    #[error(transparent)]
    Verify(#[from] SparkleVerifyError),

    /// Extraction (`hdiutil`/`ditto`) failed.
    #[error(transparent)]
    Extract(#[from] SparkleExtractError),

    /// Backup / atomic swap / quarantine step failed.
    #[error(transparent)]
    Install(#[from] SparkleInstallError),

    /// A primary failure tried to roll back via `BackupHandle::restore`,
    /// and the restore itself also failed. Both errors are preserved so
    /// the operator can see what happened at each stage.
    #[error("install failed AND rollback failed: primary={primary}, rollback={rollback}")]
    RollbackAlsoFailed {
        primary: Box<SparkleInstallPipelineError>,
        rollback: SparkleInstallError,
    },
}

/// Run the full `verify → extract → swap → quarantine → commit` pipeline.
///
/// On success the bytes at `target_app` are the new bundle, the backup
/// has been committed (deleted), and Gatekeeper's quarantine xattr has
/// been stripped.
///
/// On any failure between backup and commit, the previous bundle is
/// atomically restored at `target_app`. Steps before backup (verify,
/// extract) simply return the error — no rollback is needed because the
/// target was never touched.
pub fn install_sparkle_update(
    archive_path: &Path,
    archive_kind: ArchiveKind,
    public_key_b64: &str,
    signature_b64: &str,
    target_app: &Path,
    workspace: &SparkleWorkspace,
    runner: &Arc<dyn CommandRunner>,
) -> Result<(), SparkleInstallPipelineError> {
    // Step 1 — signature check BEFORE any filesystem mutation.
    let archive_bytes = fs::read(archive_path).map_err(SparkleInstallPipelineError::ReadArchive)?;
    verify_ed_signature(&archive_bytes, public_key_b64, signature_b64)?;
    drop(archive_bytes); // free the buffer before extraction doubles memory use

    // Step 2 — extract into staging. Still no target mutation.
    let staged_app = match archive_kind {
        ArchiveKind::Dmg => extract_dmg(
            archive_path,
            &workspace.mount_point,
            &workspace.staging_dir,
            runner,
        )?,
        ArchiveKind::Zip => extract_zip(archive_path, &workspace.staging_dir, runner)?,
    };

    // Steps 3–5 — target mutation zone. Any failure here must restore.
    let handle = move_to_backup(target_app, &workspace.backup_root)?;

    if let Err(e) = install_replacement(&staged_app, target_app) {
        return Err(rollback_or_compound(handle, e.into()));
    }
    if let Err(e) = strip_quarantine(target_app, runner) {
        return Err(rollback_or_compound(handle, e.into()));
    }

    // Step 6 — commit. If commit itself fails (backup already vanished,
    // permission issue), surface that but the target is fine — we leave
    // the installed app in place.
    handle.commit()?;
    Ok(())
}

/// Attempt `handle.restore()`; return `primary` on success, or a compound
/// error on restore failure. Factored out to keep [`install_sparkle_update`]
/// readable.
fn rollback_or_compound(
    handle: super::sparkle_pipeline::BackupHandle,
    primary: SparkleInstallPipelineError,
) -> SparkleInstallPipelineError {
    match handle.restore() {
        Ok(()) => primary,
        Err(rollback) => SparkleInstallPipelineError::RollbackAlsoFailed {
            primary: Box::new(primary),
            rollback,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::CommandOutput;
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine;
    use ed25519_dalek::{Signer, SigningKey, SECRET_KEY_LENGTH};
    use rand::{rngs::OsRng, TryRngCore};
    use std::io;
    use std::sync::Mutex;

    // ─── Signing fixtures ────────────────────────────────────────────
    //
    // Produce a random keypair + a detached Ed25519 signature for a byte
    // slice, returning the base64-encoded strings the pipeline expects.

    struct SignedFixture {
        public_key_b64: String,
        signature_b64: String,
    }

    fn sign_bytes(bytes: &[u8]) -> SignedFixture {
        let mut secret = [0u8; SECRET_KEY_LENGTH];
        OsRng.try_fill_bytes(&mut secret).unwrap();
        let signing = SigningKey::from_bytes(&secret);
        let verifying = signing.verifying_key();
        let sig = signing.sign(bytes);
        SignedFixture {
            public_key_b64: STANDARD.encode(verifying.as_bytes()),
            signature_b64: STANDARD.encode(sig.to_bytes()),
        }
    }

    // ─── ScriptedRunner — stage-aware CommandRunner fake ─────────────
    //
    // Each invocation pops the next closure and runs it. Closures may
    // perform filesystem side effects — that's how we simulate what
    // hdiutil/ditto/xattr would have done without shelling out.

    type Script = Box<dyn FnOnce(&str, &[&str]) -> io::Result<CommandOutput> + Send>;

    struct ScriptedRunner {
        scripts: Mutex<Vec<Script>>,
    }

    impl ScriptedRunner {
        fn new(scripts: Vec<Script>) -> Self {
            Self {
                scripts: Mutex::new(scripts),
            }
        }

        fn remaining(&self) -> usize {
            self.scripts.lock().unwrap().len()
        }
    }

    impl CommandRunner for ScriptedRunner {
        fn run(&self, program: &str, args: &[&str]) -> io::Result<CommandOutput> {
            let script = {
                let mut guard = self.scripts.lock().unwrap();
                assert!(
                    !guard.is_empty(),
                    "ScriptedRunner exhausted: unexpected run({program:?}, {args:?})"
                );
                guard.remove(0)
            };
            script(program, args)
        }
    }

    fn ok() -> io::Result<CommandOutput> {
        Ok(CommandOutput {
            status_code: Some(0),
            success: true,
            stdout: Vec::new(),
            stderr: Vec::new(),
        })
    }

    fn fail(stderr: &[u8]) -> io::Result<CommandOutput> {
        Ok(CommandOutput {
            status_code: Some(1),
            success: false,
            stdout: Vec::new(),
            stderr: stderr.to_vec(),
        })
    }

    fn stage_app(parent: &Path, name: &str, marker: &[u8]) -> PathBuf {
        let app = parent.join(name);
        fs::create_dir_all(app.join("Contents")).unwrap();
        fs::write(app.join("Contents/marker"), marker).unwrap();
        app
    }

    fn setup_workspace(root: &Path) -> SparkleWorkspace {
        SparkleWorkspace {
            mount_point: root.join("mount"),
            staging_dir: root.join("staging"),
            backup_root: root.join(".backup"),
        }
    }

    // ─── DMG scripts ─────────────────────────────────────────────────

    fn dmg_happy_scripts(
        mount: &Path,
        app_name: &'static str,
        new_marker: &'static [u8],
    ) -> Vec<Script> {
        let mount = mount.to_path_buf();
        vec![
            // hdiutil attach — populate mount with the new app
            Box::new(move |prog, args| {
                assert_eq!(prog, "hdiutil");
                assert_eq!(args[0], "attach");
                stage_app(&mount, app_name, new_marker);
                ok()
            }),
            // ditto — copy mount/*.app → staging/*.app
            Box::new(move |prog, args| {
                assert_eq!(prog, "ditto");
                let src = PathBuf::from(args[0]);
                let dest = PathBuf::from(args[1]);
                let marker = fs::read(src.join("Contents/marker")).unwrap();
                stage_app(
                    dest.parent().unwrap(),
                    dest.file_name().unwrap().to_str().unwrap(),
                    &marker,
                );
                ok()
            }),
            // hdiutil detach
            Box::new(|prog, args| {
                assert_eq!(prog, "hdiutil");
                assert_eq!(args[0], "detach");
                ok()
            }),
            // xattr -dr com.apple.quarantine
            Box::new(|prog, args| {
                assert_eq!(prog, "xattr");
                assert_eq!(args[0], "-dr");
                assert_eq!(args[1], "com.apple.quarantine");
                ok()
            }),
        ]
    }

    // ─── Happy paths ─────────────────────────────────────────────────

    #[test]
    fn happy_path_dmg_replaces_target_and_cleans_backup() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = setup_workspace(tmp.path());

        // Pre-existing target — the installed v1 bundle at /Applications.
        let apps_dir = tmp.path().join("Applications");
        let target = stage_app(&apps_dir, "Slack.app", b"v1");

        // Archive — any bytes will do since signing is over whatever we write.
        let archive = tmp.path().join("slack-v2.dmg");
        fs::write(&archive, b"fake-dmg-contents-v2").unwrap();
        let fx = sign_bytes(&fs::read(&archive).unwrap());

        let runner: Arc<dyn CommandRunner> = Arc::new(ScriptedRunner::new(dmg_happy_scripts(
            &workspace.mount_point,
            "Slack.app",
            b"v2",
        )));

        install_sparkle_update(
            &archive,
            ArchiveKind::Dmg,
            &fx.public_key_b64,
            &fx.signature_b64,
            &target,
            &workspace,
            &runner,
        )
        .expect("happy path must succeed");

        // Target now holds v2 bytes.
        assert_eq!(fs::read(target.join("Contents/marker")).unwrap(), b"v2");
        // Backup was committed (deleted).
        assert!(
            !workspace.backup_root.join("Slack.app").exists(),
            "committed backup must be gone"
        );
    }

    #[test]
    fn happy_path_zip_replaces_target_and_cleans_backup() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = setup_workspace(tmp.path());
        let apps_dir = tmp.path().join("Applications");
        let target = stage_app(&apps_dir, "Tower.app", b"v1");

        let archive = tmp.path().join("tower-v2.zip");
        fs::write(&archive, b"PK\x03\x04tower-v2").unwrap();
        let fx = sign_bytes(&fs::read(&archive).unwrap());

        let staging = workspace.staging_dir.clone();
        let runner: Arc<dyn CommandRunner> = Arc::new(ScriptedRunner::new(vec![
            // ditto -x -k → unpack directly into staging
            Box::new(move |prog, args| {
                assert_eq!(prog, "ditto");
                assert_eq!(args[0], "-x");
                assert_eq!(args[1], "-k");
                stage_app(&staging, "Tower.app", b"v2");
                ok()
            }),
            // xattr strip
            Box::new(|prog, args| {
                assert_eq!(prog, "xattr");
                assert_eq!(args[0], "-dr");
                ok()
            }),
        ]));

        install_sparkle_update(
            &archive,
            ArchiveKind::Zip,
            &fx.public_key_b64,
            &fx.signature_b64,
            &target,
            &workspace,
            &runner,
        )
        .expect("zip happy path must succeed");

        assert_eq!(fs::read(target.join("Contents/marker")).unwrap(), b"v2");
        assert!(!workspace.backup_root.join("Tower.app").exists());
    }

    // ─── Pre-mutation failures (verify / extract) ────────────────────

    #[test]
    fn invalid_signature_aborts_before_any_filesystem_mutation() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = setup_workspace(tmp.path());
        let apps_dir = tmp.path().join("Applications");
        let target = stage_app(&apps_dir, "Safe.app", b"original");

        let archive = tmp.path().join("archive.dmg");
        fs::write(&archive, b"archive-bytes").unwrap();
        // Sign a different payload so verification fails.
        let fx = sign_bytes(b"different bytes");

        // Runner must not be called — zero scripts.
        let runner: Arc<dyn CommandRunner> = Arc::new(ScriptedRunner::new(vec![]));

        let err = install_sparkle_update(
            &archive,
            ArchiveKind::Dmg,
            &fx.public_key_b64,
            &fx.signature_b64,
            &target,
            &workspace,
            &runner,
        )
        .unwrap_err();

        assert!(
            matches!(err, SparkleInstallPipelineError::Verify(_)),
            "expected Verify error, got {err:?}"
        );
        // Target untouched.
        assert_eq!(
            fs::read(target.join("Contents/marker")).unwrap(),
            b"original"
        );
        // No backup created.
        assert!(
            !workspace.backup_root.exists()
                || workspace.backup_root.read_dir().unwrap().next().is_none()
        );
    }

    #[test]
    fn extract_failure_aborts_before_target_mutation() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = setup_workspace(tmp.path());
        let apps_dir = tmp.path().join("Applications");
        let target = stage_app(&apps_dir, "Safe.app", b"original");

        let archive = tmp.path().join("archive.dmg");
        fs::write(&archive, b"archive-bytes").unwrap();
        let fx = sign_bytes(&fs::read(&archive).unwrap());

        // hdiutil attach fails — extract aborts; target must be untouched.
        let runner: Arc<dyn CommandRunner> =
            Arc::new(ScriptedRunner::new(vec![Box::new(|_, _| {
                fail(b"hdiutil: resource busy")
            })]));

        let err = install_sparkle_update(
            &archive,
            ArchiveKind::Dmg,
            &fx.public_key_b64,
            &fx.signature_b64,
            &target,
            &workspace,
            &runner,
        )
        .unwrap_err();

        assert!(
            matches!(err, SparkleInstallPipelineError::Extract(_)),
            "expected Extract error, got {err:?}"
        );
        assert_eq!(
            fs::read(target.join("Contents/marker")).unwrap(),
            b"original"
        );
    }

    // ─── Rollback paths (post-backup failures) ───────────────────────

    #[test]
    fn strip_quarantine_failure_restores_original_bundle() {
        // Verify + extract + install_replacement all succeed, but
        // xattr strip fails. The orchestrator must restore the backup
        // and the target must end up with the original bytes.
        let tmp = tempfile::tempdir().unwrap();
        let workspace = setup_workspace(tmp.path());
        let apps_dir = tmp.path().join("Applications");
        let target = stage_app(&apps_dir, "App.app", b"v1-original");

        let archive = tmp.path().join("archive.dmg");
        fs::write(&archive, b"dmg-bytes").unwrap();
        let fx = sign_bytes(&fs::read(&archive).unwrap());

        let mount = workspace.mount_point.clone();
        let runner: Arc<dyn CommandRunner> = Arc::new(ScriptedRunner::new(vec![
            // hdiutil attach succeeds with a v2 app
            Box::new(move |_, _| {
                stage_app(&mount, "App.app", b"v2-new");
                ok()
            }),
            // ditto copies to staging
            Box::new(move |_, args| {
                let src = PathBuf::from(args[0]);
                let dest = PathBuf::from(args[1]);
                stage_app(
                    dest.parent().unwrap(),
                    dest.file_name().unwrap().to_str().unwrap(),
                    &fs::read(src.join("Contents/marker")).unwrap(),
                );
                ok()
            }),
            // hdiutil detach
            Box::new(|_, _| ok()),
            // xattr strip FAILS — triggers rollback
            Box::new(|_, _| fail(b"xattr: operation not permitted")),
        ]));

        let err = install_sparkle_update(
            &archive,
            ArchiveKind::Dmg,
            &fx.public_key_b64,
            &fx.signature_b64,
            &target,
            &workspace,
            &runner,
        )
        .unwrap_err();

        assert!(
            matches!(err, SparkleInstallPipelineError::Install(_)),
            "expected Install error (quarantine strip), got {err:?}"
        );
        // Target was rolled back to v1.
        assert_eq!(
            fs::read(target.join("Contents/marker")).unwrap(),
            b"v1-original",
            "rollback must restore original marker"
        );
    }

    // ─── Script exhaustion sanity ────────────────────────────────────

    #[test]
    fn happy_path_consumes_every_scripted_command() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = setup_workspace(tmp.path());
        let apps_dir = tmp.path().join("Applications");
        let target = stage_app(&apps_dir, "Z.app", b"v1");
        let archive = tmp.path().join("z.dmg");
        fs::write(&archive, b"zz").unwrap();
        let fx = sign_bytes(&fs::read(&archive).unwrap());

        let scripted = Arc::new(ScriptedRunner::new(dmg_happy_scripts(
            &workspace.mount_point,
            "Z.app",
            b"v2",
        )));
        let runner: Arc<dyn CommandRunner> = scripted.clone();

        install_sparkle_update(
            &archive,
            ArchiveKind::Dmg,
            &fx.public_key_b64,
            &fx.signature_b64,
            &target,
            &workspace,
            &runner,
        )
        .unwrap();

        assert_eq!(
            scripted.remaining(),
            0,
            "pipeline must consume every expected command"
        );
    }
}
