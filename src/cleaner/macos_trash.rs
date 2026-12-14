//! Foundation Trash boundary. NSError pointers remain inside an autorelease pool.

use std::{
    ffi::{CStr, CString, OsStr},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

use cocoa::base::{id, nil};
use objc::{
    class, msg_send,
    rc::{autoreleasepool, StrongPtr},
    runtime::{Object, BOOL, NO},
    sel, sel_impl,
};

use super::CleanError;

#[link(name = "Foundation", kind = "framework")]
extern "C" {
    static NSCocoaErrorDomain: id;
    static NSPOSIXErrorDomain: id;
    static NSUnderlyingErrorKey: id;
}

fn generic_failure() -> CleanError {
    CleanError::TrashFailed {
        path: "reviewed item".into(),
        reason: "recoverable Trash operation failed".into(),
    }
}

/// Returns the location the Trash gave the item (it may rename it to avoid a clash).
pub(super) fn move_to_trash(path: &Path) -> Result<Option<PathBuf>, CleanError> {
    super::mutation_lock::refuse_if_locked()?;
    // No canonicalization or UTF-8 conversion: this is the exact verified
    // stage entry, including filesystem names that are not valid UTF-8.
    let path = CString::new(path.as_os_str().as_bytes()).map_err(|_| generic_failure())?;
    autoreleasepool(|| unsafe {
        let allocated: id = msg_send![class!(NSURL), alloc];
        let url: id = msg_send![allocated,
            initFileURLWithFileSystemRepresentation: path.as_ptr()
            isDirectory: NO
            relativeToURL: nil];
        if url.is_null() {
            return Err(generic_failure());
        }
        // init returns +1; release before draining the pool. File manager and
        // NSError are borrowed only inside this synchronous pool boundary.
        let url = StrongPtr::new(url);
        let manager: id = msg_send![class!(NSFileManager), defaultManager];
        if manager.is_null() {
            return Err(generic_failure());
        }
        let mut error: id = nil;
        let mut resulting: id = nil;
        let success: BOOL = msg_send![manager,
            trashItemAtURL: *url
            resultingItemURL: &mut resulting
            error: &mut error];
        if success != NO {
            Ok(file_system_path(resulting))
        } else if is_insufficient_space(error) {
            Err(CleanError::TrashInsufficientSpace)
        } else {
            Err(generic_failure())
        }
    })
}

/// The autoreleased URL is only read inside the caller's pool.
unsafe fn file_system_path(url: id) -> Option<PathBuf> {
    if url.is_null() {
        return None;
    }
    let representation: *const std::os::raw::c_char = msg_send![url, fileSystemRepresentation];
    (!representation.is_null())
        .then(|| PathBuf::from(OsStr::from_bytes(CStr::from_ptr(representation).to_bytes())))
}

/// The caller must keep `error` alive for this synchronous inspection.
unsafe fn is_insufficient_space(mut error: *mut Object) -> bool {
    // Bound both work and storage, even for NSError subclasses with cycles.
    let mut visited = [nil; 32];
    for index in 0..visited.len() {
        if error.is_null() || visited[..index].contains(&error) {
            return false;
        }
        let is_error: BOOL = msg_send![error, isKindOfClass: class!(NSError)];
        if is_error == NO {
            return false;
        }
        visited[index] = error;
        let domain: id = msg_send![error, domain];
        let code: isize = msg_send![error, code];
        let is_string: BOOL = msg_send![domain, isKindOfClass: class!(NSString)];
        if is_string != NO {
            let cocoa: BOOL = msg_send![domain, isEqualToString: NSCocoaErrorDomain];
            let posix: BOOL = msg_send![domain, isEqualToString: NSPOSIXErrorDomain];
            if (cocoa != NO && code == 640) || (posix != NO && code == libc::ENOSPC as isize) {
                return true;
            }
        }
        let info: id = msg_send![error, userInfo];
        let is_dictionary: BOOL = msg_send![info, isKindOfClass: class!(NSDictionary)];
        if is_dictionary == NO {
            return false;
        }
        error = msg_send![info, objectForKey: NSUnderlyingErrorKey];
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_locked_session_never_asks_the_trash() {
        crate::cleaner::mutation_lock::lock();
        let missing = std::env::temp_dir().join("emerald-locked-never-exists");
        let error = move_to_trash(&missing).unwrap_err();
        assert!(error.to_string().contains("locked"), "{error}");
    }
    use cocoa::base::{id, nil};
    use cocoa::foundation::NSString;
    use objc::rc::{autoreleasepool, StrongPtr};
    use objc::{class, msg_send, sel, sel_impl};

    unsafe fn string(value: &str) -> StrongPtr {
        StrongPtr::new(NSString::alloc(nil).init_str(value))
    }

    unsafe fn error(domain: &str, code: isize, key: &str, value: id) -> StrongPtr {
        let domain = string(domain);
        let key = string(key);
        let info: id = if value.is_null() {
            nil
        } else {
            msg_send![class!(NSDictionary), dictionaryWithObject: value forKey: *key]
        };
        let allocated: id = msg_send![class!(NSError), alloc];
        StrongPtr::new(msg_send![allocated, initWithDomain: *domain code: code userInfo: info])
    }

    #[test]
    fn cleanup_space_nserror_domains_and_codes_are_typed() {
        autoreleasepool(|| unsafe {
            for (domain, code, expected) in [
                ("NSCocoaErrorDomain", 640, true),
                ("NSPOSIXErrorDomain", libc::ENOSPC as isize, true),
                ("custom", 640, false),
                ("custom", libc::ENOSPC as isize, false),
                ("NSCocoaErrorDomain", libc::ENOSPC as isize, false),
                ("NSPOSIXErrorDomain", 640, false),
                ("NSPOSIXErrorDomain", libc::EACCES as isize, false),
                ("NSPOSIXErrorDomain", libc::EIO as isize, false),
            ] {
                let error = error(domain, code, "NSUnderlyingError", nil);
                assert_eq!(is_insufficient_space(*error), expected, "{domain}/{code}");
            }
        });
    }

    #[test]
    fn cleanup_space_nserror_underlying_error_is_inspected() {
        autoreleasepool(|| unsafe {
            let inner = error(
                "NSPOSIXErrorDomain",
                libc::ENOSPC as isize,
                "NSUnderlyingError",
                nil,
            );
            let outer = error("NSCocoaErrorDomain", 512, "NSUnderlyingError", *inner);
            assert!(is_insufficient_space(*outer));
        });
    }

    #[test]
    fn cleanup_space_nserror_messages_nil_and_wrong_class_do_not_classify() {
        autoreleasepool(|| unsafe {
            let description = string("ENOSPC: No space left on device (640/28)");
            let message = error("custom", 640, "NSLocalizedDescription", *description);
            let wrong = error("NSCocoaErrorDomain", 512, "NSUnderlyingError", *description);
            assert!(!is_insufficient_space(*message));
            assert!(!is_insufficient_space(*wrong));
            assert!(!is_insufficient_space(*description));
            assert!(!is_insufficient_space(nil));
        });
    }

    #[test]
    fn cleanup_space_nserror_deep_chain_stops_at_bound() {
        autoreleasepool(|| unsafe {
            let mut chain = error("NSCocoaErrorDomain", 640, "NSUnderlyingError", nil);
            for _ in 0..80 {
                chain = error("custom", 1, "NSUnderlyingError", *chain);
            }
            assert!(!is_insufficient_space(*chain));
        });
    }

    // A real NSError subclass supplies a cyclic underlying error without
    // retaining a permanent cycle: each dictionary lives only until pool drain.
    extern "C" fn cyclic_user_info(this: &Object, _: objc::runtime::Sel) -> id {
        unsafe {
            let key = string("NSUnderlyingError");
            msg_send![class!(NSDictionary), dictionaryWithObject: this forKey: *key]
        }
    }

    #[test]
    fn cleanup_space_nserror_cycle_terminates() {
        static CLASS: std::sync::OnceLock<&'static objc::runtime::Class> =
            std::sync::OnceLock::new();
        autoreleasepool(|| unsafe {
            let class = CLASS.get_or_init(|| {
                let mut decl = objc::declare::ClassDecl::new(
                    "EmeraldCleanupSpaceCyclicError",
                    class!(NSError),
                )
                .unwrap();
                decl.add_method(
                    sel!(userInfo),
                    cyclic_user_info as extern "C" fn(&Object, objc::runtime::Sel) -> id,
                );
                decl.register()
            });
            let domain = string("custom");
            let allocated: id = msg_send![*class, alloc];
            let error = StrongPtr::new(
                msg_send![allocated, initWithDomain: *domain code: 1_isize userInfo: nil],
            );
            assert!(!is_insufficient_space(*error));
        });
    }

    #[test]
    fn cleanup_space_embedded_nul_is_rejected_before_platform_mutation() {
        use std::ffi::OsStr;
        let path = Path::new(OsStr::from_bytes(b"/not-a-trash-target\0suffix"));
        assert!(matches!(
            move_to_trash(path),
            Err(CleanError::TrashFailed { .. })
        ));
    }

    #[test]
    fn the_trash_location_url_becomes_the_exact_path_including_non_ascii_names() {
        autoreleasepool(|| unsafe {
            for path in [
                "/Users/x/.Trash/node_modules 21.22.07",
                "/tmp/프로젝트/target",
            ] {
                let raw = std::ffi::CString::new(path).unwrap();
                let allocated: id = msg_send![class!(NSURL), alloc];
                let url: id = msg_send![allocated,
                    initFileURLWithFileSystemRepresentation: raw.as_ptr()
                    isDirectory: NO
                    relativeToURL: nil];
                let url = StrongPtr::new(url);
                assert_eq!(
                    super::file_system_path(*url),
                    Some(std::path::PathBuf::from(path))
                );
            }
            assert_eq!(super::file_system_path(nil), None);
        });
    }
}
