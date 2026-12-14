//! Selected Mail Downloads copies; never message or mailbox contents.
use super::filesystem_inventory::{open_descriptor_child, DescriptorDirectory};
use crate::cleaner::FileIdentity;
use std::fs::File;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

pub(crate) struct Candidate {
    pub path: PathBuf,
    pub size: u64,
    pub source_id: &'static str,
    pub modified_at_unix: Option<i64>,
    pub identity: FileIdentity,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LocationState {
    Pending,
    Scanned,
    Missing,
    Unavailable,
    Partial,
    Cancelled,
}
pub(crate) struct Location {
    pub source_id: &'static str,
    pub relative_path: PathBuf,
    pub state: LocationState,
}
#[derive(Default)]
pub(crate) struct Outcome {
    pub candidates: Vec<Candidate>,
    pub locations: Vec<Location>,
    pub reviewed: u64,
    pub unavailable: u64,
    pub skipped: u64,
    pub cancelled: bool,
    pub identity_changed: bool,
    pub entry_limit: bool,
    pub finding_limit: bool,
}
pub(crate) fn scan(
    root: &Path,
    identity: &FileIdentity,
    direct: bool,
    min_size_mib: u64,
    mut cancel: impl FnMut() -> bool,
    mut progress: impl FnMut(u64),
) -> anyhow::Result<Outcome> {
    let minimum = min_size_mib
        .checked_mul(1_048_576)
        .filter(|_| min_size_mib >= 1)
        .ok_or_else(|| anyhow::anyhow!("Invalid minimum file size"))?;
    let mut outcome = Outcome {
        locations: locations(root, direct)?,
        ..Outcome::default()
    };
    let held = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(root)?;
    if !identity.matches_scope_root(&FileIdentity::from_metadata(&held.metadata()?)) {
        outcome.identity_changed = true;
        return Ok(outcome);
    }
    validate_package_ancestors(&held, root)?;
    progress(0);
    for index in 0..outcome.locations.len() {
        if cancel() {
            outcome.cancelled = true;
            outcome.locations[index].state = LocationState::Cancelled;
            break;
        }
        let relative = outcome.locations[index].relative_path.clone();
        let handle = match open_package_free_relative(&held, root, &relative) {
            Ok(handle) => handle,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                outcome.locations[index].state = LocationState::Missing;
                continue;
            }
            _ => {
                outcome.unavailable += 1;
                outcome.locations[index].state = LocationState::Unavailable;
                continue;
            }
        };
        let valid = handle
            .metadata()
            .is_ok_and(|m| m.is_dir() && identity.same_volume(&FileIdentity::from_metadata(&m)));
        if !valid {
            outcome.unavailable += 1;
            outcome.locations[index].state = LocationState::Unavailable;
            continue;
        }
        let prior_unavailable = outcome.unavailable;
        walk(
            &handle,
            &root.join(relative),
            identity,
            outcome.locations[index].source_id,
            minimum,
            0,
            &mut outcome,
            &mut cancel,
            &mut progress,
        );
        outcome.locations[index].state = if outcome.cancelled {
            LocationState::Cancelled
        } else if outcome.entry_limit
            || outcome.finding_limit
            || outcome.unavailable > prior_unavailable
        {
            LocationState::Partial
        } else {
            LocationState::Scanned
        };
        if outcome.cancelled || outcome.entry_limit || outcome.finding_limit {
            break;
        }
    }
    if std::fs::symlink_metadata(root)
        .ok()
        .is_none_or(|m| !identity.matches_scope_root(&FileIdentity::from_metadata(&m)))
    {
        outcome.identity_changed = true;
        outcome.candidates.clear();
    }
    outcome
        .candidates
        .sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
    progress(outcome.reviewed);
    Ok(outcome)
}

fn protected(path: &Path) -> bool {
    path.extension().is_some_and(|ext| {
        matches!(
            ext.to_string_lossy().to_ascii_lowercase().as_str(),
            "db" | "plist"
                | "emlx"
                | "mbox"
                | "wal"
                | "shm"
                | "app"
                | "bundle"
                | "framework"
                | "photoslibrary"
                | "mailbox"
                | "photolibrary"
                | "pages"
                | "numbers"
                | "key"
                | "rtfd"
                | "playground"
                | "xcworkspace"
                | "xcodeproj"
                | "pkg"
                | "plugin"
                | "kext"
                | "prefpane"
                | "qlgenerator"
                | "saver"
                | "appex"
                | "xpc"
                | "workflow"
        )
    })
}

/// Resolve only ordinary directories, checking each component before it can become a parent.
pub(crate) fn open_package_free_relative(
    root: &File,
    root_path: &Path,
    relative: &Path,
) -> std::io::Result<File> {
    let mut handle = root.try_clone()?;
    let mut path = root_path.to_owned();
    let root_identity = FileIdentity::from_metadata(&handle.metadata()?);
    require_ordinary_directory(&handle, &path)?;
    for component in relative.components() {
        let std::path::Component::Normal(name) = component else {
            return Err(std::io::ErrorKind::InvalidInput.into());
        };
        handle =
            open_descriptor_child(&handle, name)?.ok_or(std::io::ErrorKind::PermissionDenied)?;
        path.push(name);
        if !root_identity.same_volume(&FileIdentity::from_metadata(&handle.metadata()?)) {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        require_ordinary_directory(&handle, &path)?;
    }
    Ok(handle)
}

/// A directly selected folder still cannot authorize the contents of a package ancestor.
pub(crate) fn validate_package_ancestors(handle: &File, path: &Path) -> std::io::Result<()> {
    let selected_path = path.canonicalize()?;
    require_ordinary_directory(handle, &selected_path)?;
    let mut ancestor = selected_path.clone();
    while ancestor.pop() {
        // Metadata queries avoid requesting a directory open outside the selected grant.
        // Bind each fresh native package result to its before/after inode, volume and attribute state.
        let before = std::fs::symlink_metadata(&ancestor)?;
        if directory_package_from_metadata(&ancestor, &before)? {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
    }
    // Ensure ancestry validation did not outlive the held selected directory or its package state.
    require_ordinary_directory(handle, &selected_path)
}

fn require_ordinary_directory(handle: &File, path: &Path) -> std::io::Result<()> {
    if directory_is_package(handle, path)? {
        Err(std::io::ErrorKind::PermissionDenied.into())
    } else {
        Ok(())
    }
}

fn directory_metadata_matches(before: &std::fs::Metadata, current: &std::fs::Metadata) -> bool {
    before.is_dir()
        && current.is_dir()
        && FileIdentity::from_metadata(current) == FileIdentity::from_metadata(before)
        && current.ctime() == before.ctime()
        && current.ctime_nsec() == before.ctime_nsec()
}

fn directory_package_from_metadata(
    path: &Path,
    before: &std::fs::Metadata,
) -> std::io::Result<bool> {
    if !directory_metadata_matches(before, &std::fs::symlink_metadata(path)?) {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    let is_package = package_property(path, before)?;
    if !directory_metadata_matches(before, &std::fs::symlink_metadata(path)?) {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    Ok(is_package)
}

fn directory_is_package(handle: &File, path: &Path) -> std::io::Result<bool> {
    let before = handle.metadata()?;
    let is_package = directory_package_from_metadata(path, &before)?;
    if !directory_metadata_matches(&before, &handle.metadata()?) {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    Ok(is_package)
}

#[cfg(not(target_os = "macos"))]
fn package_property(_path: &Path, _metadata: &std::fs::Metadata) -> std::io::Result<bool> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(target_os = "macos")]
fn package_property(path: &Path, metadata: &std::fs::Metadata) -> std::io::Result<bool> {
    use core_foundation::{
        base::{Boolean, CFRelease, CFType, CFTypeRef, TCFType},
        boolean::CFBoolean,
        error::CFErrorRef,
        number::CFNumber,
        string::CFStringRef,
        url::{
            kCFURLIsPackageKey, kCFURLVolumeURLKey, CFURLCreateFileReferenceURL, CFURLRef, CFURL,
        },
    };

    // Public SDK APIs absent from core-foundation-sys 0.8.7's declarations.
    // FileIdentifierKey requires macOS 13.3; the app's minimum is macOS 14.
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFURLFileIdentifierKey: CFStringRef;
        fn CFURLCopyResourcePropertyForKey(
            url: CFURLRef,
            key: CFStringRef,
            value: *mut CFTypeRef,
            error: *mut CFErrorRef,
        ) -> Boolean;
    }
    fn unavailable() -> std::io::Error {
        std::io::ErrorKind::PermissionDenied.into()
    }
    fn property(url: &CFURL, key: CFStringRef) -> std::io::Result<CFType> {
        let mut value = std::ptr::null();
        // The Copy API returns a retained value. NULL or any error fails closed; no path-bearing error is retained.
        let ok = unsafe {
            CFURLCopyResourcePropertyForKey(
                url.as_concrete_TypeRef(),
                key,
                &mut value,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 || value.is_null() {
            if !value.is_null() {
                unsafe {
                    CFRelease(value);
                }
            }
            return Err(unavailable());
        }
        Ok(unsafe { CFType::wrap_under_create_rule(value) })
    }

    // Fresh reference URLs bind classification to an object across pathname renames and avoid stale URL caches.
    let url = CFURL::from_path(path, true).ok_or_else(unavailable)?;
    let reference = unsafe {
        CFURLCreateFileReferenceURL(
            std::ptr::null(),
            url.as_concrete_TypeRef(),
            std::ptr::null_mut(),
        )
    };
    if reference.is_null() {
        return Err(unavailable());
    }
    let reference = unsafe { CFURL::wrap_under_create_rule(reference) };
    let inode = property(&reference, unsafe { kCFURLFileIdentifierKey })?
        .downcast::<CFNumber>()
        .and_then(|number| number.to_i64())
        .ok_or_else(unavailable)? as u64;
    let volume = property(&reference, unsafe { kCFURLVolumeURLKey })?
        .downcast::<CFURL>()
        .and_then(|url| url.to_path())
        .ok_or_else(unavailable)?;
    if inode != metadata.ino() || std::fs::metadata(volume)?.dev() != metadata.dev() {
        return Err(unavailable());
    }
    property(&reference, unsafe { kCFURLIsPackageKey })?
        .downcast::<CFBoolean>()
        .map(bool::from)
        .ok_or_else(unavailable)
}

fn locations(root: &Path, direct: bool) -> anyhow::Result<Vec<Location>> {
    let components = root.components().map(|c| c.as_os_str()).collect::<Vec<_>>();
    anyhow::ensure!(
        !components.iter().any(|name| protected(Path::new(name)))
            && !components
                .windows(2)
                .any(|pair| pair[0] == "Mail" && pair[1].to_string_lossy().starts_with('V')),
        "Mail originals and package contents are excluded"
    );
    let roots = if direct {
        anyhow::ensure!(
            root.ends_with("Library/Mail Downloads"),
            "Select the expected Mail Downloads folder"
        );
        let source = if root.ends_with("Containers/com.apple.mail/Data/Library/Mail Downloads") {
            "container-mail-downloads"
        } else {
            "mail-downloads"
        };
        vec![("", source)]
    } else {
        anyhow::ensure!(
            root.file_name().is_some_and(|n| n == "Library"),
            "Select Library"
        );
        vec![
            ("Mail Downloads", "mail-downloads"),
            (
                "Containers/com.apple.mail/Data/Library/Mail Downloads",
                "container-mail-downloads",
            ),
        ]
    };
    Ok(roots
        .into_iter()
        .map(|(path, source_id)| Location {
            source_id,
            relative_path: path.into(),
            state: LocationState::Pending,
        })
        .collect())
}

#[allow(clippy::too_many_arguments)]
fn walk(
    handle: &File,
    path: &Path,
    root_identity: &FileIdentity,
    source_id: &'static str,
    minimum: u64,
    depth: usize,
    outcome: &mut Outcome,
    cancel: &mut impl FnMut() -> bool,
    progress: &mut impl FnMut(u64),
) {
    match directory_is_package(handle, path) {
        Ok(false) => {}
        Ok(true) => {
            outcome.skipped += 1;
            return;
        }
        Err(_) => {
            outcome.unavailable += 1;
            return;
        }
    }
    if depth >= 128 {
        outcome.entry_limit = true;
        return;
    }
    let Ok(mut entries) = DescriptorDirectory::new(handle) else {
        outcome.unavailable += 1;
        return;
    };
    loop {
        if cancel() {
            outcome.cancelled = true;
            break;
        }
        if outcome.reviewed >= 20_000 {
            outcome.entry_limit = true;
            break;
        }
        let name = match entries.next_name() {
            Ok(Some(name)) => name,
            Ok(None) => break,
            Err(_) => {
                outcome.unavailable += 1;
                break;
            }
        };
        outcome.reviewed += 1;
        if outcome.reviewed.is_multiple_of(64) {
            progress(outcome.reviewed);
        }
        if crate::cleaner::is_stage_name(&name) {
            continue;
        }
        let child_path = path.join(&name);
        // Exclude protected files and package directories before opening or descending.
        if protected(&child_path)
            || (path.file_name().is_some_and(|n| n == "Mail")
                && name.to_string_lossy().starts_with('V'))
        {
            outcome.skipped += 1;
            continue;
        }
        let child = match open_descriptor_child(handle, &name) {
            Ok(Some(child)) => child,
            Ok(None) => {
                outcome.skipped += 1;
                continue;
            }
            Err(_) => {
                outcome.unavailable += 1;
                continue;
            }
        };
        let Ok(metadata) = child.metadata() else {
            outcome.unavailable += 1;
            continue;
        };
        let identity = FileIdentity::from_metadata(&metadata);
        if !identity.same_volume(root_identity) {
            outcome.skipped += 1;
            continue;
        }
        if metadata.is_dir() {
            walk(
                &child,
                &child_path,
                root_identity,
                source_id,
                minimum,
                depth + 1,
                outcome,
                cancel,
                progress,
            );
        } else if metadata.is_file() && metadata.nlink() == 1 && metadata.len() >= minimum {
            outcome.candidates.push(Candidate {
                path: child_path,
                size: metadata.len(),
                source_id,
                modified_at_unix: Some(metadata.mtime()),
                identity,
            });
            if outcome.candidates.len() >= 2_000 {
                outcome.finding_limit = true;
            }
        } else {
            outcome.skipped += 1;
        }
        if outcome.cancelled || outcome.entry_limit || outcome.finding_limit {
            break;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    // Package-ancestor validation fails closed when any ancestor's ctime moves, and
    // parallel tests constantly churn the shared $TMPDIR. Fixtures therefore live in a
    // dedicated base that only one test thread mutates at a time (reentrant per thread,
    // since some tests hold two fixtures).
    static QUIET_BASE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    thread_local! {
        static QUIET_BASE_LEASE: std::cell::RefCell<(usize, Option<std::sync::MutexGuard<'static, ()>>)> =
            const { std::cell::RefCell::new((0, None)) };
    }
    struct QuietBaseLease;
    impl QuietBaseLease {
        fn acquire() -> Self {
            QUIET_BASE_LEASE.with(|lease| {
                let mut lease = lease.borrow_mut();
                if lease.0 == 0 {
                    lease.1 = Some(QUIET_BASE_LOCK.lock().unwrap_or_else(|p| p.into_inner()));
                }
                lease.0 += 1;
            });
            Self
        }
    }
    impl Drop for QuietBaseLease {
        fn drop(&mut self) {
            QUIET_BASE_LEASE.with(|lease| {
                let mut lease = lease.borrow_mut();
                lease.0 -= 1;
                if lease.0 == 0 {
                    lease.1 = None;
                }
            });
        }
    }

    /// A tempdir whose ancestors no concurrently running test mutates.
    pub(crate) struct QuietTempDir {
        temp: tempfile::TempDir,
        // Declared last: the directory is removed while the base is still leased.
        _lease: QuietBaseLease,
    }
    impl QuietTempDir {
        pub(crate) fn path(&self) -> &Path {
            self.temp.path()
        }
    }

    pub(crate) fn quiet_tempdir() -> QuietTempDir {
        let lease = QuietBaseLease::acquire();
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/tmp/selected-mail-fixtures");
        std::fs::create_dir_all(&base).unwrap();
        QuietTempDir {
            temp: tempfile::tempdir_in(base).unwrap(),
            _lease: lease,
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn selected_mail_metadata_only_ancestor_package_checks_preserve_safety() {
        use std::os::unix::fs::PermissionsExt;
        let temp = quiet_tempdir();
        let ancestor = temp.path().join("ancestor.custom-package");
        std::fs::create_dir(&ancestor).unwrap();
        // Metadata is sufficient: no directory-listing read permission is granted here.
        std::fs::set_permissions(&ancestor, std::fs::Permissions::from_mode(0o111)).unwrap();
        let before = std::fs::symlink_metadata(&ancestor).unwrap();
        let ordinary = directory_package_from_metadata(&ancestor, &before);
        std::fs::set_permissions(&ancestor, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!ordinary.unwrap());
        mark_package(&ancestor);
        let marked = std::fs::symlink_metadata(&ancestor).unwrap();
        assert!(directory_package_from_metadata(&ancestor, &marked).unwrap());
        assert!(directory_package_from_metadata(&ancestor, &before).is_err());
        assert!(directory_package_from_metadata(&temp.path().join("missing"), &marked).is_err());
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn mark_package(path: &Path) {
        let mut finder_info = [0_u8; 32];
        finder_info[8] = 0x20;
        let hex = finder_info
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let result = std::process::Command::new("/usr/bin/xattr")
            .args(["-wx", "com.apple.FinderInfo", &hex])
            .arg(path)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn selected_mail_custom_package_descendants_are_not_candidates() {
        let temp = quiet_tempdir();
        let root = temp.path().join("Library");
        file(&root.join("Mail Downloads/ordinary/keep.pdf"), 1_048_576);
        let package = root.join("Mail Downloads/custom.emerald-review-package");
        file(&package.join("private.pdf"), 1_048_576);
        mark_package(&package);
        let result = run(&root, false);
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(
            result.candidates[0].path,
            root.join("Mail Downloads/ordinary/keep.pdf")
        );
        assert_eq!(
            std::fs::metadata(package.join("private.pdf"))
                .unwrap()
                .len(),
            1_048_576
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn selected_mail_custom_package_root_ancestors_cannot_authorize_scanning() {
        for direct in [false, true] {
            let temp = quiet_tempdir();
            let package = temp.path().join("custom.emerald-review-package");
            let library = package.join("Library");
            file(&library.join("Mail Downloads/private.pdf"), 1_048_576);
            mark_package(&package);
            let root = if direct {
                library.join("Mail Downloads")
            } else {
                library
            };
            assert!(scan(
                &root,
                &FileIdentity::capture(&root).unwrap(),
                direct,
                1,
                || false,
                |_| {}
            )
            .is_err());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn selected_mail_custom_package_allowlist_intermediates_are_unavailable() {
        let temp = quiet_tempdir();
        let root = temp.path().join("Library");
        file(
            &root.join("Containers/com.apple.mail/Data/Library/Mail Downloads/private.pdf"),
            1_048_576,
        );
        mark_package(&root.join("Containers"));
        let result = run(&root, false);
        assert!(result.candidates.is_empty());
        assert_eq!(result.locations[1].state, LocationState::Unavailable);
        assert!(result.unavailable > 0);
    }

    fn file(path: &Path, size: u64) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::File::create(path).unwrap().set_len(size).unwrap();
    }

    #[test]
    fn selected_mail_only_download_copies_above_threshold_preserve_originals() {
        let temp = quiet_tempdir();
        let root = temp.path().join("Library");
        let chosen = root.join("Mail Downloads/a.pdf");
        file(&chosen, 1_048_576);
        file(&root.join("Mail Downloads/small.pdf"), 4);
        file(
            &root.join("Mail Downloads/excluded.mbox/large.pdf"),
            2_000_000,
        );
        let original = root.join("Mail/V10/account/box.mbox/Attachments/keep.pdf");
        file(&original, 4);
        std::fs::write(&original, b"keep").unwrap();
        let result = scan(
            &root,
            &FileIdentity::capture(&root).unwrap(),
            false,
            1,
            || false,
            |_| {},
        )
        .unwrap();
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(result.candidates[0].path, chosen);
        assert_eq!(result.candidates[0].size, 1_048_576);
        assert_eq!(std::fs::read(original).unwrap(), b"keep");
    }

    fn run(root: &Path, direct: bool) -> Outcome {
        scan(
            root,
            &FileIdentity::capture(root).unwrap(),
            direct,
            1,
            || false,
            |_| {},
        )
        .unwrap()
    }

    #[test]
    fn selected_mail_allowlist_sources_mtime_and_direct_roots() {
        use std::os::unix::fs::MetadataExt;
        let temp = quiet_tempdir();
        let root = temp.path().join("Library");
        for path in [
            "Mail Downloads/a.pdf",
            "Containers/com.apple.mail/Data/Library/Mail Downloads/b.pdf",
        ] {
            file(&root.join(path), 1_048_576);
        }
        let result = run(&root, false);
        assert_eq!(result.candidates.len(), 2);
        assert!(result
            .locations
            .iter()
            .all(|l| l.state == LocationState::Scanned));
        let a = result
            .candidates
            .iter()
            .find(|c| c.source_id == "mail-downloads")
            .unwrap();
        assert_eq!(
            a.modified_at_unix,
            Some(std::fs::metadata(&a.path).unwrap().mtime())
        );
        for (path, source) in [
            ("Mail Downloads", "mail-downloads"),
            (
                "Containers/com.apple.mail/Data/Library/Mail Downloads",
                "container-mail-downloads",
            ),
        ] {
            let direct = run(&root.join(path), true);
            assert_eq!(direct.candidates.len(), 1);
            assert_eq!(direct.candidates[0].source_id, source);
        }
    }

    #[test]
    fn selected_mail_rejects_unexpected_roots_original_ancestors_and_invalid_thresholds() {
        let temp = quiet_tempdir();
        for (path, direct) in [
            ("Downloads", false),
            ("Mail Downloads", true),
            ("Mail/V10/Library/Mail Downloads", true),
            ("box.mbox/Library/Mail Downloads", true),
            ("app.APP/Library", false),
            ("Mail/V10/Library", false),
        ] {
            let root = temp.path().join(path);
            std::fs::create_dir_all(&root).unwrap();
            assert!(
                scan(
                    &root,
                    &FileIdentity::capture(&root).unwrap(),
                    direct,
                    1,
                    || false,
                    |_| {}
                )
                .is_err(),
                "{path}"
            );
        }
        let root = temp.path().join("Library");
        std::fs::create_dir_all(&root).unwrap();
        for threshold in [0, u64::MAX] {
            assert!(scan(
                &root,
                &FileIdentity::capture(&root).unwrap(),
                false,
                threshold,
                || false,
                |_| {}
            )
            .is_err());
        }
    }

    #[test]
    fn selected_mail_missing_denied_and_pending_locations_are_distinct() {
        use std::os::unix::fs::PermissionsExt;
        let temp = quiet_tempdir();
        let root = temp.path().join("Library");
        let downloads = root.join("Mail Downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        let result = run(&root, false);
        assert_eq!(result.locations[0].state, LocationState::Scanned);
        assert_eq!(result.locations[1].state, LocationState::Missing);
        std::fs::set_permissions(&downloads, std::fs::Permissions::from_mode(0o000)).unwrap();
        let result = run(&root, false);
        std::fs::set_permissions(&downloads, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(result.locations[0].state, LocationState::Unavailable);
        assert!(result.unavailable > 0);
        let result = scan(
            &root,
            &FileIdentity::capture(&root).unwrap(),
            false,
            1,
            || true,
            |_| {},
        )
        .unwrap();
        assert!(result.cancelled);
        assert_eq!(result.locations[0].state, LocationState::Cancelled);
        assert_eq!(result.locations[1].state, LocationState::Pending);
    }

    #[test]
    fn selected_mail_excludes_packages_protected_files_symlinks_and_hardlinks() {
        let temp = quiet_tempdir();
        let root = temp.path().join("Library");
        let downloads = root.join("Mail Downloads");
        file(&downloads.join("safe.pdf"), 1_048_576);
        for extension in [
            "app",
            "bundle",
            "framework",
            "photoslibrary",
            "mailbox",
            "mbox",
        ] {
            file(
                &downloads.join(format!("excluded.{extension}/large.pdf")),
                1_048_576,
            );
        }
        for extension in ["db", "plist", "emlx", "mbox", "wal", "shm", "DB"] {
            file(&downloads.join(format!("protected.{extension}")), 1_048_576);
        }
        file(&downloads.join("shared.pdf"), 1_048_576);
        std::fs::hard_link(
            downloads.join("shared.pdf"),
            temp.path().join("outside-link"),
        )
        .unwrap();
        std::os::unix::fs::symlink(&downloads, downloads.join("escape")).unwrap();
        let container = root.join("Containers/com.apple.mail/Data/Library");
        std::fs::create_dir_all(&container).unwrap();
        std::os::unix::fs::symlink(&downloads, container.join("Mail Downloads")).unwrap();
        let result = run(&root, false);
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(result.candidates[0].path, downloads.join("safe.pdf"));
        assert_eq!(result.locations[1].state, LocationState::Unavailable);
    }

    #[test]
    fn selected_mail_finding_depth_and_entry_limits_leave_later_location_pending() {
        for kind in ["finding", "depth", "entry"] {
            let temp = quiet_tempdir();
            let root = temp.path().join("Library");
            let downloads = root.join("Mail Downloads");
            std::fs::create_dir_all(&downloads).unwrap();
            match kind {
                "finding" => {
                    for n in 0..2001 {
                        file(&downloads.join(format!("{n}.pdf")), 1_048_576);
                    }
                }
                "entry" => {
                    for n in 0..20_001 {
                        file(&downloads.join(format!("{n}.pdf")), 1);
                    }
                }
                _ => {
                    let mut parent = downloads;
                    for _ in 0..129 {
                        parent.push("d");
                    }
                    std::fs::create_dir_all(parent).unwrap();
                }
            }
            let result = run(&root, false);
            assert_eq!(result.locations[0].state, LocationState::Partial, "{kind}");
            assert_eq!(result.locations[1].state, LocationState::Pending, "{kind}");
            if kind == "finding" {
                assert_eq!(result.candidates.len(), 2000);
                assert!(result.finding_limit);
            } else {
                assert!(result.entry_limit);
            }
        }
    }

    #[test]
    fn selected_mail_excludes_original_style_subtrees_and_document_packages() {
        let temp = quiet_tempdir();
        let root = temp.path().join("Library");
        file(&root.join("Mail Downloads/keep.pdf"), 1_048_576);
        for path in [
            "Mail/V10/Attachments/original.pdf",
            "document.pages/Data/preview.pdf",
            "text.rtfd/picture.pdf",
            "image.photolibrary/private.pdf",
        ] {
            file(&root.join("Mail Downloads").join(path), 1_048_576);
        }
        let result = run(&root, false);
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(
            result.candidates[0].path,
            root.join("Mail Downloads/keep.pdf")
        );
    }

    #[test]
    fn selected_mail_root_identity_change_during_scan_discards_candidates() {
        let temp = quiet_tempdir();
        let root = temp.path().join("Library");
        file(&root.join("Mail Downloads/a.pdf"), 1_048_576);
        let mut replaced = false;
        let result = scan(
            &root,
            &FileIdentity::capture(&root).unwrap(),
            false,
            1,
            || false,
            |current| {
                if current == 0 && !replaced {
                    replaced = true;
                    std::fs::rename(&root, temp.path().join("SavedLibrary")).unwrap();
                    std::fs::create_dir(&root).unwrap();
                }
            },
        )
        .unwrap();
        assert!(result.identity_changed);
        assert!(result.candidates.is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn selected_mail_package_classifier_binds_to_open_directory_and_fails_closed() {
        let temp = quiet_tempdir();
        let package = temp.path().join("custom.emerald-review-package");
        let ordinary = temp.path().join("ordinary");
        std::fs::create_dir(&package).unwrap();
        std::fs::create_dir(&ordinary).unwrap();
        mark_package(&package);
        let held = File::open(&package).unwrap();
        assert!(directory_is_package(&held, &package).unwrap());
        // A safe classification for a different directory cannot authorize this descriptor.
        assert!(directory_is_package(&held, &ordinary).is_err());
        assert!(package_property(&ordinary, &held.metadata().unwrap()).is_err());
        assert!(package_property(&temp.path().join("missing"), &held.metadata().unwrap()).is_err());
    }
}
