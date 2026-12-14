//! Sparkle archive extraction — DMG via `hdiutil`, ZIP via `ditto`.
//!
//! Both extractors shell out through the injected [`CommandRunner`] so unit
//! tests can fake the macOS toolchain without mounting real disk images.
//! Each returns the path to a freshly-staged `.app` bundle that the install
//! pipeline (`sparkle_pipeline::install_replacement`) then atomically moves
//! into `/Applications`.
//!
//! ## DMG flow
//!
//! 1. `hdiutil attach -nobrowse -readonly -mountpoint <mp> <dmg>`
//! 2. Scan `<mp>` for the first top-level `.app` bundle.
//! 3. `ditto <mp>/<App>.app <staging>/<App>.app` — `ditto` is used (not
//!    `cp -R`) because it preserves extended attributes, resource forks,
//!    and HFS+ metadata that some apps still depend on.
//! 4. `hdiutil detach -force <mp>` — best effort. Detach failures are
//!    *not* surfaced; the staged copy is already safe in `<staging>` and
//!    a lingering read-only mount will not block the install. Shell-level
//!    cleanup catches the mount at reboot.
//!
//! ## ZIP flow
//!
//! `ditto -x -k <zip> <staging>` unpacks the archive directly into the
//! staging directory. `ditto` is preferred over `unzip` because Apple
//! ZIPs commonly encode AppleDouble metadata (`__MACOSX/._*`) which
//! `unzip` either expands noisily or silently drops; `ditto -k`
//! understands the format and strips it correctly.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use thiserror::Error;

use crate::utils::CommandRunner;

/// Errors produced by the extractors.
///
/// All failures are surfaced with the stderr body of the underlying tool
/// where possible — Sparkle installs are rare and loud, and an operator
/// chasing a broken update benefits from the raw tool output.
#[derive(Debug, Error)]
pub enum SparkleExtractError {
    /// `hdiutil attach` returned non-zero or could not be spawned.
    #[error("hdiutil attach failed: {reason}")]
    HdiutilAttachFailed { reason: String },

    /// `ditto` returned non-zero or could not be spawned. Covers both the
    /// DMG copy step and the ZIP expansion step.
    #[error("ditto failed: {reason}")]
    DittoFailed { reason: String },

    /// Extraction succeeded but no `.app` bundle was found at the top
    /// level of the mount / staging directory.
    #[error("no .app bundle found after extraction")]
    NoAppBundleFound,

    /// Filesystem-level failure while preparing directories.
    #[error("filesystem error: {0}")]
    Io(#[from] std::io::Error),
}

/// Find the first `.app` bundle directly under `dir` (non-recursive).
///
/// Only the top level is searched: `.app` bundles embedded inside
/// frameworks or resources are intentionally ignored. Sparkle enclosures
/// always place the primary bundle at the root of the archive.
#[must_use]
pub fn find_app_bundle_in(dir: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) == Some("app") && path.is_dir() {
            return Some(path);
        }
    }
    None
}

/// Mount a Sparkle DMG, copy the first `.app` into `staging_dir`, then detach.
///
/// On success returns `<staging_dir>/<App>.app`. The DMG is mounted read-only
/// at `mount_point`. `mount_point` and `staging_dir` are created if missing.
///
/// Detach is best-effort: its outcome never changes the function's return
/// value. If the copy succeeded, a failed detach merely leaks a read-only
/// mount that macOS reclaims at reboot.
pub fn extract_dmg(
    dmg: &Path,
    mount_point: &Path,
    staging_dir: &Path,
    runner: &Arc<dyn CommandRunner>,
) -> Result<PathBuf, SparkleExtractError> {
    fs::create_dir_all(mount_point)?;
    fs::create_dir_all(staging_dir)?;

    let dmg_s = dmg.to_string_lossy();
    let mount_s = mount_point.to_string_lossy();

    let attach = runner
        .run(
            "hdiutil",
            &[
                "attach",
                "-nobrowse",
                "-readonly",
                "-mountpoint",
                &mount_s,
                &dmg_s,
            ],
        )
        .map_err(|e| SparkleExtractError::HdiutilAttachFailed {
            reason: format!("spawn failed: {e}"),
        })?;
    if !attach.success {
        return Err(SparkleExtractError::HdiutilAttachFailed {
            reason: attach.stderr_str().trim().to_string(),
        });
    }

    // Capture the copy result before unconditionally detaching, so a
    // failed copy still releases the mount.
    let copy_result = copy_app_from_mount(mount_point, staging_dir, runner);

    // Best-effort detach. Ignore both the spawn error and non-zero exit —
    // the caller cares about the staged copy, not mount hygiene.
    let _ = runner.run("hdiutil", &["detach", "-force", &mount_s]);

    copy_result
}

/// Unpack a Sparkle ZIP into `staging_dir` and return the staged `.app`.
///
/// Uses `ditto -x -k <zip> <staging_dir>` — the same encoding Apple uses
/// when producing signed ZIP archives on macOS. `staging_dir` is created
/// if missing.
pub fn extract_zip(
    zip: &Path,
    staging_dir: &Path,
    runner: &Arc<dyn CommandRunner>,
) -> Result<PathBuf, SparkleExtractError> {
    fs::create_dir_all(staging_dir)?;
    let zip_s = zip.to_string_lossy();
    let stage_s = staging_dir.to_string_lossy();

    let out = runner
        .run("ditto", &["-x", "-k", &zip_s, &stage_s])
        .map_err(|e| SparkleExtractError::DittoFailed {
            reason: format!("spawn failed: {e}"),
        })?;
    if !out.success {
        return Err(SparkleExtractError::DittoFailed {
            reason: out.stderr_str().trim().to_string(),
        });
    }
    find_app_bundle_in(staging_dir).ok_or(SparkleExtractError::NoAppBundleFound)
}

// Private — the mount→scan→ditto sandwich lives in its own function so
// `extract_dmg` can wrap it with unconditional detach on both paths.
fn copy_app_from_mount(
    mount_point: &Path,
    staging_dir: &Path,
    runner: &Arc<dyn CommandRunner>,
) -> Result<PathBuf, SparkleExtractError> {
    let app = find_app_bundle_in(mount_point).ok_or(SparkleExtractError::NoAppBundleFound)?;
    let file_name = app
        .file_name()
        .ok_or(SparkleExtractError::NoAppBundleFound)?;
    let dest = staging_dir.join(file_name);

    let src_s = app.to_string_lossy();
    let dest_s = dest.to_string_lossy();
    let out =
        runner
            .run("ditto", &[&src_s, &dest_s])
            .map_err(|e| SparkleExtractError::DittoFailed {
                reason: format!("spawn failed: {e}"),
            })?;
    if !out.success {
        return Err(SparkleExtractError::DittoFailed {
            reason: out.stderr_str().trim().to_string(),
        });
    }
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::CommandOutput;
    use std::io;
    use std::sync::Mutex;

    // ─── ScriptedRunner — stage-aware CommandRunner fake ─────────────
    //
    // Each invocation pops the next closure off the front of `scripts`,
    // passes it (program, args), and returns its result. Closures can
    // perform filesystem side effects — that's the whole point: we
    // simulate what hdiutil/ditto would have done, without shelling out.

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

    // ─── find_app_bundle_in ──────────────────────────────────────────

    #[test]
    fn find_app_returns_top_level_bundle() {
        let tmp = tempfile::tempdir().unwrap();
        stage_app(tmp.path(), "Test.app", b"hi");
        let got = find_app_bundle_in(tmp.path()).expect("bundle must be found");
        assert_eq!(got.file_name().unwrap().to_str().unwrap(), "Test.app");
    }

    #[test]
    fn find_app_returns_none_when_absent() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("readme.txt"), b"no app here").unwrap();
        assert_eq!(find_app_bundle_in(tmp.path()), None);
    }

    #[test]
    fn find_app_ignores_file_named_foo_dot_app() {
        // A plain file with `.app` extension must not be picked up.
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("NotABundle.app"), b"file, not dir").unwrap();
        assert_eq!(find_app_bundle_in(tmp.path()), None);
    }

    #[test]
    fn find_app_returns_none_for_missing_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("no-such-dir");
        assert_eq!(find_app_bundle_in(&missing), None);
    }

    // ─── extract_dmg ─────────────────────────────────────────────────

    #[test]
    fn extract_dmg_happy_path_returns_staged_app() {
        let tmp = tempfile::tempdir().unwrap();
        let dmg = tmp.path().join("app.dmg");
        fs::write(&dmg, b"fake-dmg-bytes").unwrap();
        let mount = tmp.path().join("mount");
        let staging = tmp.path().join("staging");

        let mount_for_attach = mount.clone();
        let runner: Arc<dyn CommandRunner> = Arc::new(ScriptedRunner::new(vec![
            // hdiutil attach — populate the mount with a fake .app.
            Box::new(move |prog, args| {
                assert_eq!(prog, "hdiutil");
                assert_eq!(args[0], "attach");
                assert!(args.contains(&"-readonly"));
                stage_app(&mount_for_attach, "Slack.app", b"v2");
                ok()
            }),
            // ditto — emulate copy from mount → staging.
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
            // hdiutil detach — success.
            Box::new(|prog, args| {
                assert_eq!(prog, "hdiutil");
                assert_eq!(args[0], "detach");
                ok()
            }),
        ]));

        let staged = extract_dmg(&dmg, &mount, &staging, &runner).unwrap();
        assert_eq!(staged, staging.join("Slack.app"));
        assert_eq!(fs::read(staged.join("Contents/marker")).unwrap(), b"v2");
    }

    #[test]
    fn extract_dmg_surfaces_attach_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let dmg = tmp.path().join("app.dmg");
        fs::write(&dmg, b"").unwrap();
        let runner: Arc<dyn CommandRunner> =
            Arc::new(ScriptedRunner::new(vec![Box::new(|_, _| {
                fail(b"hdiutil: attach failed - corrupt image")
            })]));

        let err = extract_dmg(
            &dmg,
            &tmp.path().join("mount"),
            &tmp.path().join("staging"),
            &runner,
        )
        .unwrap_err();
        match err {
            SparkleExtractError::HdiutilAttachFailed { reason } => {
                assert!(reason.contains("corrupt image"), "got: {reason}");
            }
            other => panic!("expected HdiutilAttachFailed, got {other:?}"),
        }
    }

    #[test]
    fn extract_dmg_errors_when_mount_has_no_app_but_still_detaches() {
        // Mount succeeds but is empty. copy_app_from_mount must produce
        // NoAppBundleFound, and the detach step must still fire — we
        // assert this by giving the runner exactly two scripts (attach,
        // detach) and verifying both are consumed.
        let tmp = tempfile::tempdir().unwrap();
        let dmg = tmp.path().join("app.dmg");
        fs::write(&dmg, b"").unwrap();
        let mount = tmp.path().join("mount");
        let staging = tmp.path().join("staging");

        let runner_impl = Arc::new(ScriptedRunner::new(vec![
            Box::new(|prog, _| {
                assert_eq!(prog, "hdiutil");
                ok()
            }),
            Box::new(|prog, args| {
                assert_eq!(prog, "hdiutil");
                assert_eq!(args[0], "detach");
                ok()
            }),
        ]));
        let runner: Arc<dyn CommandRunner> = runner_impl.clone();

        let err = extract_dmg(&dmg, &mount, &staging, &runner).unwrap_err();
        assert!(matches!(err, SparkleExtractError::NoAppBundleFound));
        assert_eq!(
            runner_impl.remaining(),
            0,
            "detach must run even when no .app is found"
        );
    }

    #[test]
    fn extract_dmg_errors_on_ditto_failure_but_still_detaches() {
        let tmp = tempfile::tempdir().unwrap();
        let dmg = tmp.path().join("app.dmg");
        fs::write(&dmg, b"").unwrap();
        let mount = tmp.path().join("mount");
        let staging = tmp.path().join("staging");

        let mount_for_attach = mount.clone();
        let runner_impl = Arc::new(ScriptedRunner::new(vec![
            Box::new(move |_, _| {
                stage_app(&mount_for_attach, "X.app", b"x");
                ok()
            }),
            Box::new(|prog, _| {
                assert_eq!(prog, "ditto");
                fail(b"ditto: permission denied")
            }),
            Box::new(|prog, args| {
                assert_eq!(prog, "hdiutil");
                assert_eq!(args[0], "detach");
                ok()
            }),
        ]));
        let runner: Arc<dyn CommandRunner> = runner_impl.clone();

        let err = extract_dmg(&dmg, &mount, &staging, &runner).unwrap_err();
        match err {
            SparkleExtractError::DittoFailed { reason } => {
                assert!(reason.contains("permission denied"), "got: {reason}");
            }
            other => panic!("expected DittoFailed, got {other:?}"),
        }
        assert_eq!(runner_impl.remaining(), 0, "detach must still run");
    }

    #[test]
    fn extract_dmg_tolerates_detach_failure() {
        // Copy succeeds, detach fails — function must still return the
        // staged path. Mount leak is acceptable; it clears at reboot.
        let tmp = tempfile::tempdir().unwrap();
        let dmg = tmp.path().join("app.dmg");
        fs::write(&dmg, b"").unwrap();
        let mount = tmp.path().join("mount");
        let staging = tmp.path().join("staging");

        let mount_for_attach = mount.clone();
        let runner: Arc<dyn CommandRunner> = Arc::new(ScriptedRunner::new(vec![
            Box::new(move |_, _| {
                stage_app(&mount_for_attach, "Good.app", b"ok");
                ok()
            }),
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
            // Detach returns non-zero.
            Box::new(|_, _| fail(b"hdiutil: cannot detach, resource busy")),
        ]));

        let staged = extract_dmg(&dmg, &mount, &staging, &runner)
            .expect("detach failure must not fail the extraction");
        assert_eq!(staged, staging.join("Good.app"));
    }

    // ─── extract_zip ─────────────────────────────────────────────────

    #[test]
    fn extract_zip_happy_path_returns_staged_app() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("app.zip");
        fs::write(&zip, b"PK\x03\x04fake").unwrap();
        let staging = tmp.path().join("staging");

        let staging_for_ditto = staging.clone();
        let runner: Arc<dyn CommandRunner> =
            Arc::new(ScriptedRunner::new(vec![Box::new(move |prog, args| {
                assert_eq!(prog, "ditto");
                assert_eq!(args[0], "-x");
                assert_eq!(args[1], "-k");
                // Materialize the unzipped .app in staging.
                stage_app(&staging_for_ditto, "Tower.app", b"expanded");
                ok()
            })]));

        let staged = extract_zip(&zip, &staging, &runner).unwrap();
        assert_eq!(staged, staging.join("Tower.app"));
        assert_eq!(
            fs::read(staged.join("Contents/marker")).unwrap(),
            b"expanded"
        );
    }

    #[test]
    fn extract_zip_surfaces_ditto_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("app.zip");
        fs::write(&zip, b"").unwrap();
        let runner: Arc<dyn CommandRunner> =
            Arc::new(ScriptedRunner::new(vec![Box::new(|_, _| {
                fail(b"ditto: unable to open source")
            })]));
        let err = extract_zip(&zip, &tmp.path().join("staging"), &runner).unwrap_err();
        match err {
            SparkleExtractError::DittoFailed { reason } => {
                assert!(reason.contains("unable to open"), "got: {reason}");
            }
            other => panic!("expected DittoFailed, got {other:?}"),
        }
    }

    #[test]
    fn extract_zip_errors_when_no_app_bundle_after_unpack() {
        // ditto succeeds but unpacks a non-.app archive (e.g. accidentally
        // a plain tarball of source files). Must fail the extraction.
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("weird.zip");
        fs::write(&zip, b"").unwrap();
        let staging = tmp.path().join("staging");
        let staging_for_ditto = staging.clone();
        let runner: Arc<dyn CommandRunner> =
            Arc::new(ScriptedRunner::new(vec![Box::new(move |_, _| {
                fs::create_dir_all(&staging_for_ditto).unwrap();
                fs::write(staging_for_ditto.join("README.md"), b"hi").unwrap();
                ok()
            })]));
        let err = extract_zip(&zip, &staging, &runner).unwrap_err();
        assert!(matches!(err, SparkleExtractError::NoAppBundleFound));
    }
}
