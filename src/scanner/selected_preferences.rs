//! Bounded, top-level plist observation. No ownership inference or mutation authority.
use super::filesystem_inventory::DescriptorDirectory;
use crate::cleaner::FileIdentity;
use plist::stream::{Event, Reader};
use std::ffi::{CString, OsStr, OsString};
use std::fs::File;
use std::io::{Cursor, Read};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    ValidXml,
    ValidBinary,
    Malformed,
    PermissionDenied,
    Unreadable,
    NoFollowExcluded,
    NotRegularFile,
    SizeLimit,
    StructureLimit,
    UnsupportedFormat,
    IdentityChanged,
}

#[derive(Clone)]
pub(crate) struct Item {
    pub name: OsString,
    pub size: Option<u64>,
    pub state: State,
    pub identity: Option<FileIdentity>,
    change_time: Option<(i64, i64)>,
}

#[derive(Clone, Copy)]
pub(crate) struct Budget {
    pub entries: u64,
    pub results: usize,
    pub file_bytes: u64,
    pub total_bytes: u64,
    pub duration: Duration,
}
impl Default for Budget {
    fn default() -> Self {
        Self {
            entries: 10_000,
            results: 1_000,
            file_bytes: 1_048_576,
            total_bytes: 16_777_216,
            duration: Duration::from_secs(5),
        }
    }
}

#[derive(Default)]
pub(crate) struct Outcome {
    pub items: Vec<Item>,
    pub examined: u64,
    pub skipped: u64,
    pub cancelled: bool,
    pub entry_limit: bool,
    pub result_limit: bool,
    pub byte_limit: bool,
    pub deadline: bool,
    pub unavailable: bool,
}

/// Descriptor-relative and nonblocking even if a regular entry becomes a FIFO.
pub(crate) fn open_child(root: &File, name: &OsStr) -> std::io::Result<File> {
    if name.as_bytes().contains(&b'/') || name == ".." {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let name = CString::new(name.as_bytes())?;
    let fd = unsafe {
        libc::openat(
            root.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

pub(crate) fn scan(
    root: &File,
    budget: Budget,
    mut cancelled: impl FnMut() -> bool,
) -> std::io::Result<Outcome> {
    // A fresh open description avoids sharing a readdir offset with the authority.
    let directory_handle = open_child(root, OsStr::new("."))?;
    let mut directory = DescriptorDirectory::new(&directory_handle)?;
    let started = Instant::now();
    let mut out = Outcome::default();
    let mut total_bytes = 0;
    loop {
        if cancelled() {
            out.cancelled = true;
            break;
        }
        if started.elapsed() >= budget.duration {
            out.deadline = true;
            break;
        }
        let name = match directory.next_name() {
            Ok(Some(name)) => name,
            Ok(None) => break,
            Err(_) => {
                out.unavailable = true;
                break;
            }
        };
        if out.examined >= budget.entries {
            out.entry_limit = true;
            break;
        }
        out.examined += 1;
        if !std::path::Path::new(&name)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("plist"))
        {
            out.skipped += 1;
            continue;
        }
        if out.items.len() >= budget.results {
            out.result_limit = true;
            break;
        }
        let mut item = Item {
            name,
            size: None,
            state: State::Unreadable,
            identity: None,
            change_time: None,
        };
        match open_child(root, &item.name) {
            Err(e) => {
                item.state = if e.raw_os_error() == Some(libc::ELOOP) {
                    State::NoFollowExcluded
                } else if e.kind() == std::io::ErrorKind::PermissionDenied {
                    State::PermissionDenied
                } else {
                    State::Unreadable
                };
            }
            Ok(mut file) => {
                if let Ok(meta) = file.metadata() {
                    if !meta.is_file() {
                        item.state = State::NotRegularFile;
                    } else {
                        item.size = Some(meta.len());
                        item.identity = Some(FileIdentity::from_metadata(&meta));
                        item.change_time = Some((meta.ctime(), meta.ctime_nsec()));
                        if meta.len() > budget.file_bytes {
                            item.state = State::SizeLimit;
                        } else if total_bytes + meta.len() > budget.total_bytes {
                            out.byte_limit = true;
                            break;
                        } else {
                            let mut bytes = Vec::new();
                            match (&mut file)
                                .take(budget.file_bytes.min(budget.total_bytes - total_bytes))
                                .read_to_end(&mut bytes)
                            {
                                Err(_) => item.state = State::Unreadable,
                                Ok(_) if bytes.len() as u64 > budget.file_bytes => {
                                    item.state = State::SizeLimit
                                }
                                Ok(_) => {
                                    total_bytes += bytes.len() as u64;
                                    item.state = validate_bytes(&bytes, || {
                                        cancelled() || started.elapsed() >= budget.duration
                                    });
                                }
                            }
                        }
                        if !file
                            .metadata()
                            .is_ok_and(|m| Some(FileIdentity::from_metadata(&m)) == item.identity)
                            || !identity_matches(root, &item)
                        {
                            item.state = State::IdentityChanged;
                        }
                    }
                }
            }
        }
        out.items.push(item);
    }
    out.items.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

pub(crate) fn identity_matches(root: &File, item: &Item) -> bool {
    let Some(expected) = &item.identity else {
        return true;
    };
    open_child(root, &item.name)
        .and_then(|f| f.metadata())
        .is_ok_and(|m| {
            m.is_file()
                && FileIdentity::from_metadata(&m) == *expected
                && item.change_time == Some((m.ctime(), m.ctime_nsec()))
        })
}

fn validate_bytes(bytes: &[u8], mut stop: impl FnMut() -> bool) -> State {
    let binary = bytes.starts_with(b"bplist");
    let xml = bytes.iter().copied().find(|c| !c.is_ascii_whitespace()) == Some(b'<')
        || bytes.starts_with(&[0xef, 0xbb, 0xbf])
        || bytes.starts_with(&[0xff, 0xfe])
        || bytes.starts_with(&[0xfe, 0xff]);
    if !binary && !xml {
        return if bytes.is_empty() {
            State::Malformed
        } else {
            State::UnsupportedFormat
        };
    }
    if xml {
        // The plist reader ignores unknown XML entities; do not call that valid.
        // UTF-16 XML is left uncertain rather than misreported as damaged.
        if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
            return State::UnsupportedFormat;
        }
        let mut xml_reader = quick_xml::Reader::from_reader(bytes);
        let mut buffer = Vec::new();
        loop {
            if stop() {
                return State::StructureLimit;
            }
            match xml_reader.read_event_into(&mut buffer) {
                Ok(quick_xml::events::Event::DocType(d)) if d.contains(&b'[') => {
                    return State::UnsupportedFormat
                }
                Ok(quick_xml::events::Event::GeneralRef(r)) => {
                    let name: &[u8] = r.as_ref();
                    if !name.starts_with(b"#")
                        && ![b"amp".as_slice(), b"lt", b"gt", b"quot", b"apos"].contains(&name)
                    {
                        return State::Malformed;
                    }
                }
                Ok(quick_xml::events::Event::Eof) => break,
                Err(_) => return State::Malformed,
                _ => (),
            }
            buffer.clear();
        }
    }
    // Stream first: cap depth/events/expanded scalar bytes before building a Value.
    let mut events = Vec::new();
    let mut depth: usize = 0;
    let mut scalar_bytes = 0;
    for event in Reader::new(Cursor::new(bytes)) {
        if stop() || events.len() >= 20_000 {
            return State::StructureLimit;
        }
        let event = match event {
            Ok(e) => e,
            Err(_) => return State::Malformed,
        };
        match &event {
            Event::StartArray(_) | Event::StartDictionary(_) => {
                depth += 1;
                if depth > 64 {
                    return State::StructureLimit;
                }
            }
            Event::EndCollection => depth = depth.saturating_sub(1),
            Event::Data(d) => scalar_bytes += d.len(),
            Event::String(s) => scalar_bytes += s.len(),
            _ => (),
        }
        if scalar_bytes > 2_097_152 {
            return State::StructureLimit;
        }
        events.push(Ok(event));
    }
    if stop() {
        return State::StructureLimit;
    }
    match plist::Value::from_events(events) {
        Ok(_) => {
            if binary {
                State::ValidBinary
            } else {
                State::ValidXml
            }
        }
        Err(_) => State::Malformed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};
    const XML: &[u8] =
        b"<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>a</key><true/></dict></plist>";
    fn run(root: &std::path::Path, budget: Budget) -> Outcome {
        scan(&File::open(root).unwrap(), budget, || false).unwrap()
    }

    #[test]
    fn selected_preferences_valid_xml_binary_and_malformed_are_not_ownership() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("valid.plist"), XML).unwrap();
        plist::Value::Boolean(true)
            .to_file_binary(root.path().join("binary.plist"))
            .unwrap();
        std::fs::write(root.path().join("truncated.plist"), b"<plist><dict>").unwrap();
        std::fs::write(root.path().join("truncated-binary.plist"), b"bplist00").unwrap();
        std::fs::write(root.path().join("legacy.plist"), b"{ a = b; }").unwrap();
        let out = run(root.path(), Budget::default());
        assert_eq!(
            out.items.iter().map(|i| i.state).collect::<Vec<_>>(),
            vec![
                State::ValidBinary,
                State::UnsupportedFormat,
                State::Malformed,
                State::Malformed,
                State::ValidXml
            ]
        );
        assert_eq!(std::fs::read(root.path().join("valid.plist")).unwrap(), XML);
    }

    #[test]
    fn selected_preferences_no_follow_no_recursion_and_fifo_do_not_read_outside() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("outside.plist"), XML).unwrap();
        symlink(
            outside.path().join("outside.plist"),
            root.path().join("link.plist"),
        )
        .unwrap();
        symlink(outside.path(), root.path().join("linked-dir.plist")).unwrap();
        std::fs::create_dir(root.path().join("folder.plist")).unwrap();
        std::fs::write(root.path().join("folder.plist/nested.plist"), XML).unwrap();
        let fifo = CString::new(root.path().join("pipe.plist").as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let out = run(root.path(), Budget::default());
        assert_eq!(out.items.len(), 4);
        assert!(out
            .items
            .iter()
            .all(|i| matches!(i.state, State::NoFollowExcluded | State::NotRegularFile)));
        assert!(open_child(
            &File::open(root.path()).unwrap(),
            OsStr::new("../outside.plist")
        )
        .is_err());
    }

    #[test]
    fn selected_preferences_identity_replacement_is_rejected() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("a.plist");
        std::fs::write(&path, XML).unwrap();
        let out = run(root.path(), Budget::default());
        std::fs::rename(&path, root.path().join("held")).unwrap();
        std::fs::write(&path, XML).unwrap();
        assert!(!identity_matches(
            &File::open(root.path()).unwrap(),
            &out.items[0]
        ));
        std::fs::remove_file(&path).unwrap();
        symlink("held", &path).unwrap();
        assert!(!identity_matches(
            &File::open(root.path()).unwrap(),
            &out.items[0]
        ));
    }

    #[test]
    fn selected_preferences_budgets_cancel_empty_and_rescan() {
        let root = tempfile::tempdir().unwrap();
        assert!(run(root.path(), Budget::default()).items.is_empty());
        for i in 0..20 {
            std::fs::write(root.path().join(format!("{i}.plist")), XML).unwrap();
        }
        assert!(
            run(
                root.path(),
                Budget {
                    entries: 3,
                    ..Budget::default()
                }
            )
            .entry_limit
        );
        assert!(
            run(
                root.path(),
                Budget {
                    results: 2,
                    ..Budget::default()
                }
            )
            .result_limit
        );
        assert!(
            run(
                root.path(),
                Budget {
                    total_bytes: 1,
                    ..Budget::default()
                }
            )
            .byte_limit
        );
        assert!(
            run(
                root.path(),
                Budget {
                    duration: Duration::ZERO,
                    ..Budget::default()
                }
            )
            .deadline
        );
        assert!(
            scan(&File::open(root.path()).unwrap(), Budget::default(), || {
                true
            })
            .unwrap()
            .cancelled
        );
        let held = File::open(root.path()).unwrap();
        for _ in 0..2 {
            assert_eq!(
                scan(&held, Budget::default(), || false)
                    .unwrap()
                    .items
                    .len(),
                20
            );
        }
        assert!(run(
            root.path(),
            Budget {
                file_bytes: 1,
                ..Budget::default()
            }
        )
        .items
        .iter()
        .all(|i| i.state == State::SizeLimit));
    }

    #[test]
    fn selected_preferences_permission_failure_is_not_malformed_or_empty() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("denied.plist");
        std::fs::write(&path, XML).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let out = run(root.path(), Budget::default());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            out.items[0].state,
            State::PermissionDenied,
            "run focused test as an unprivileged user"
        );
    }

    #[test]
    fn selected_preferences_depth_limit_and_parser_cancel_are_uncertain() {
        let deep = format!(
            "<plist>{}<true/>{}</plist>",
            "<array>".repeat(70),
            "</array>".repeat(70)
        );
        assert_eq!(
            validate_bytes(deep.as_bytes(), || false),
            State::StructureLimit
        );
        assert_eq!(validate_bytes(XML, || true), State::StructureLimit);
        assert_eq!(
            validate_bytes(b"<plist><dict><key>missing</key></dict></plist>", || false),
            State::Malformed
        );
    }

    #[test]
    fn selected_preferences_large_result_set_is_bounded_and_external_entities_not_loaded() {
        let root = tempfile::tempdir().unwrap();
        for i in 0..1_001 {
            std::fs::write(root.path().join(format!("{i}.plist")), XML).unwrap();
        }
        let out = run(root.path(), Budget::default());
        assert_eq!(out.items.len(), 1_000);
        assert!(out.result_limit);
        let entity = b"<!DOCTYPE plist [<!ENTITY x SYSTEM 'file:///not-authorized'>]><plist><string>&x;</string></plist>";
        assert!(!matches!(
            validate_bytes(entity, || false),
            State::ValidXml | State::ValidBinary
        ));
    }

    #[test]
    fn selected_preferences_in_place_change_with_restored_mtime_is_stale() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("a.plist");
        std::fs::write(&path, b"<plist><dict>").unwrap();
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        let out = run(root.path(), Budget::default());
        std::fs::write(&path, b"<plist><oops>").unwrap();
        File::open(&path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(modified))
            .unwrap();
        assert!(!identity_matches(
            &File::open(root.path()).unwrap(),
            &out.items[0]
        ));
    }
}
