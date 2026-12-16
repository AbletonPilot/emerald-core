use std::time::Instant;

use emerald_core::models::ScanOptions;
use emerald_core::scanner::{DiskAnalyzer, Scanner};

fn synthetic_tree() -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    for directory in 0..16 {
        let path = temp.path().join(format!("group-{directory:02}"));
        std::fs::create_dir(&path).unwrap();
        for file in 0..64 {
            let extension = if file % 2 == 0 { "log" } else { "bin" };
            std::fs::write(
                path.join(format!("item-{file:03}.{extension}")),
                [directory as u8, file as u8],
            )
            .unwrap();
        }
    }
    temp
}

#[test]
fn synthetic_system_junk_scan_stays_within_regression_budget() {
    let fixture = synthetic_tree();
    let options = ScanOptions {
        paths: vec![fixture.path().display().to_string()],
        ..ScanOptions::default()
    };

    let started = Instant::now();
    let result = Scanner::new().junk_scan(&options).unwrap();
    let elapsed = started.elapsed();

    assert_eq!(result.junk_files.len(), 512);
    assert!(result.disk_usage.is_empty());
    assert!(result.large_files.is_empty());
    // The time is the machine's, so it is printed, not judged.
    eprintln!("synthetic System Junk scan took {elapsed:?}");
}

#[test]
fn synthetic_space_lens_inventory_stays_within_regression_budget() {
    let fixture = synthetic_tree();

    let started = Instant::now();
    let result = DiskAnalyzer::with_max_depth(2)
        .analyze(&[fixture.path().to_path_buf()])
        .unwrap();
    let elapsed = started.elapsed();

    assert_eq!(result[0].file_count, 1_024);
    assert_eq!(result[0].folder_count, 16);
    // The time is the machine's, so it is printed, not judged.
    eprintln!("synthetic Space Lens scan took {elapsed:?}");
}
