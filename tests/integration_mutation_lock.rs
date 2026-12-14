//! The shipped read-only verification lock is process-wide: once the FFI turns it on, a
//! cleanup prepared on any thread is refused and the file stays.

use emerald_core::cleaner::{Cleaner, MutationScope};
use emerald_core::models::{CleanupOptions, FileInfo, JunkCategory};

#[test]
fn the_ffi_lock_refuses_changes_on_every_thread() {
    let temp = tempfile::TempDir::new().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let file = root.join("kept.tmp");
    std::fs::write(&file, b"keep").unwrap();
    let files = vec![FileInfo {
        path: file.clone(),
        size: 4,
        category: JunkCategory::SystemJunk,
        modified: None,
        is_safe_to_delete: true,
    }];

    emerald_core::ffi::lock_all_changes();
    let refused = std::thread::spawn(move || {
        let cleaner = Cleaner::new();
        let plan = cleaner
            .prepare_cleanup(
                &files,
                &CleanupOptions::permanent(),
                MutationScope::confined_to(&root).unwrap(),
            )
            .unwrap();
        cleaner.execute_cleanup(plan).is_err()
    })
    .join()
    .unwrap();

    assert!(refused);
    assert!(emerald_core::cleaner::mutation_lock::is_locked());
    assert_eq!(std::fs::read(&file).unwrap(), b"keep");
}
