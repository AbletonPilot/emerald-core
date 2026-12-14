//! Stage 35 evidence: every read-only scanner on a large, realistic tree on disk. Over a
//! million files, terabyte-sized (sparse) files, very long names and deep paths, folders that
//! cannot be opened, links that loop or point outside, several categories, planted duplicates
//! and similar images. Each scan must finish with a result (partial where something could not
//! be read), never fail because of one item. Nothing is changed: only scans run.
//!
//! Run explicitly (it writes about a million empty files under target/verification/stage35):
//!   cargo test --release --locked --no-default-features --features app-store \
//!     --test integration_realistic_large_fixture -- --ignored --nocapture
//! EMERALD_FIXTURE_FILES sets the bulk file count (default 1,050,000).

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Instant;

use emerald_core::ffi::{
    CancellationToken, EmeraldEngine, FfiProgressCallback, FfiProgressInfo, FfiScanDepth,
};

struct Quiet;
impl FfiProgressCallback for Quiet {
    fn on_progress(&self, _: FfiProgressInfo) {}
}

/// Restores the locked folders even when an assertion fails, so the tree can be removed.
struct Unlock(Vec<PathBuf>);
impl Drop for Unlock {
    fn drop(&mut self) {
        for path in &self.0 {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755));
        }
    }
}

fn content(seed: u64, len: usize) -> Vec<u8> {
    let mut state = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    (0..len)
        .map(|_| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as u8
        })
        .collect()
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn similar_png(path: &Path, shift: u32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    image::RgbImage::from_fn(64, 64, |x, y| {
        let band = if ((x + shift) / 4).is_multiple_of(2) {
            210_u32
        } else {
            40
        };
        image::Rgb([(band + (y * 2) % 30) as u8; 3])
    })
    .save(path)
    .unwrap();
}

fn timed<T>(label: &str, scan: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let value = scan();
    println!("{label}: {:.2?}", started.elapsed());
    value
}

#[test]
#[ignore = "writes about a million files; run explicitly for stage evidence"]
fn every_scanner_finishes_on_a_large_realistic_tree() {
    let bulk: usize = std::env::var("EMERALD_FIXTURE_FILES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(1_050_000);
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/verification/stage35");
    std::fs::create_dir_all(&base).unwrap();
    let temp = tempfile::Builder::new()
        .prefix("realistic-fixture-")
        .tempdir_in(&base)
        .unwrap();
    let root = temp.path().canonicalize().unwrap();
    let documents = root.join("Documents");
    let library = root.join("Library");
    let downloads = root.join("Downloads");

    let started = Instant::now();
    // The bulk: empty files of many kinds in 1,000 folders.
    let kinds = [
        "txt", "jpg", "mov", "pdf", "swift", "zip", "mp3", "json", "rs", "dmg",
    ];
    let per_folder = bulk.div_ceil(1_000);
    for folder in 0..1_000 {
        let dir = documents.join(format!("Bulk/{:03}/Nested {}", folder, folder % 17));
        std::fs::create_dir_all(&dir).unwrap();
        for index in 0..per_folder {
            if folder * per_folder + index >= bulk {
                break;
            }
            std::fs::File::create(dir.join(format!("item {index}.{}", kinds[index % kinds.len()])))
                .unwrap();
        }
    }
    // Terabyte-sized sparse files: their logical size, no disk blocks.
    for (name, size) in [
        ("Archive.sparseimage", 2_000_000_000_000_u64),
        ("VM Disk.img", 1_500_000_000_000),
    ] {
        std::fs::File::create(documents.join(name))
            .unwrap()
            .set_len(size)
            .unwrap();
    }
    // A name at the 255-byte limit (Korean, three bytes a letter) and a path 40 folders deep.
    write(
        &documents.join(format!("{}.pdf", "보고서".repeat(28))),
        &content(1, 2_048),
    );
    let mut deep = documents.join("Deep");
    for level in 0..40 {
        deep = deep.join(format!("level {level:02}"));
    }
    write(&deep.join("deep note.txt"), &content(2, 4_096));
    // Planted duplicates: 25 groups of 2–4 copies, 50–400 KB, no two groups the same size.
    for group in 0..25_u64 {
        let bytes = content(100 + group, 1_024 * (50 + 14 * group as usize));
        for copy in 0..(2 + group % 3) {
            write(
                &documents.join(format!(
                    "Projects/Client {copy}/Copy {group}-{copy} of report.pdf"
                )),
                &bytes,
            );
        }
    }
    // Similar photos.
    for shift in 0..3 {
        similar_png(
            &documents.join(format!("Pictures/Trip/photo {shift}.png")),
            shift,
        );
    }
    // Folders that cannot be opened: one holds a duplicate, one a photo.
    let locked_copy = documents.join("Locked Copies");
    write(
        &locked_copy.join("hidden copy.pdf"),
        &content(100, 1_024 * 50),
    );
    let locked_photo = documents.join("Pictures/Locked");
    similar_png(&locked_photo.join("hidden photo.png"), 1);
    // Links: a loop, one outside the folder, one to nothing.
    std::os::unix::fs::symlink(&documents, documents.join("Loop")).unwrap();
    std::os::unix::fs::symlink("/etc", documents.join("Outside")).unwrap();
    std::os::unix::fs::symlink(documents.join("missing"), documents.join("Dangling")).unwrap();
    // A small project with a planted (fake) key, split so the source itself holds no key.
    write(
        &documents.join("Projects/web/package.json"),
        b"{\"name\":\"web\"}",
    );
    write(
        &documents.join("Projects/web/.env"),
        concat!(
            "STRIPE_SECRET_KEY=sk_",
            "live_",
            "0000000000000000000000000000fixture",
            "\n"
        )
        .as_bytes(),
    );
    // A Library: caches, logs, Xcode build data, one folder that cannot be opened.
    for index in 0..300 {
        write(
            &library.join(format!(
                "Caches/com.example.app{}/blob {index}.cache",
                index % 9
            )),
            &content(index, 8_192),
        );
    }
    for index in 0..50 {
        write(
            &library.join(format!("Logs/app {index}.log")),
            &content(500 + index, 4_096),
        );
    }
    write(
        &library.join("Developer/Xcode/DerivedData/App-abc/Build/Intermediates/a.o"),
        &content(7, 65_536),
    );
    let locked_cache = library.join("Caches/com.locked.app");
    write(&locked_cache.join("blob.cache"), &content(8, 4_096));
    // Downloads: installers, archives, an unfinished download.
    for (name, len) in [
        ("Installer.dmg", 300_000),
        ("Photos.zip", 120_000),
        ("Movie.mov.crdownload", 50_000),
    ] {
        write(&downloads.join(name), &content(len as u64, len));
    }
    let _unlock = Unlock(vec![
        locked_copy.clone(),
        locked_photo.clone(),
        locked_cache.clone(),
    ]);
    for locked in [&locked_copy, &locked_photo, &locked_cache] {
        std::fs::set_permissions(locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    }
    println!(
        "fixture: {bulk} bulk files written in {:.2?}",
        started.elapsed()
    );

    let engine = EmeraldEngine::new();
    let grant = |path: &Path| {
        engine
            .register_selected_root(path.display().to_string())
            .unwrap()
            .authority_id
    };
    let (documents_id, library_id, downloads_id) =
        (grant(&documents), grant(&library), grant(&downloads));
    let project_id = grant(&documents.join("Projects/web"));
    let token = CancellationToken::new();

    let storage = timed("storage", || {
        engine.analyze_selected_root(documents_id.clone(), None, None, 1, Box::new(Quiet), &token)
    })
    .expect("Storage finishes with a result");
    println!(
        "storage: {} entries, {} files, {} folders, {} bytes, {:?}, {} reviewed, {} unavailable",
        storage.entries.len(),
        storage.total_files,
        storage.total_folders,
        storage.total_size,
        storage.coverage.terminal,
        storage.coverage.reviewed_entries,
        storage.coverage.unavailable_entries
    );
    assert!(
        storage.total_size >= 3_500_000_000_000,
        "the sparse files count by their size"
    );

    let large = timed("large files", || {
        engine.scan_large_files_selected_root(documents_id.clone(), 1_000_000_000, 1_000, &token)
    })
    .expect("Large & Old Files finishes with a result");
    println!(
        "large files: {} rows, {:?}, {:?}",
        large.files.len(),
        large.terminal,
        large.issue_reasons
    );
    assert_eq!(large.files.len(), 2, "both terabyte files are listed");

    let duplicates = timed("duplicates", || {
        engine.find_duplicates_selected_root(documents_id.clone(), 1, &token)
    })
    .expect("Duplicates finishes with a result");
    println!(
        "duplicates: {} groups, {} files seen, {} full hashes, {} not checked",
        duplicates.total_groups,
        duplicates.metrics.files_seen,
        duplicates.metrics.full_hashes,
        duplicates.not_checked_count
    );
    assert_eq!(
        duplicates.total_groups, 25,
        "every planted group, nothing else"
    );
    assert!(
        duplicates.not_checked_count >= 1,
        "the locked folder is counted"
    );

    let similar = timed("similar images", || {
        engine.scan_similar_images_review_selected_root(documents_id.clone(), 10, 0, &token)
    })
    .expect("Similar Images finishes with a result");
    println!(
        "similar images: {} groups, {} scanned, {} not checked",
        similar.result.total_groups,
        similar.result.total_images_scanned,
        similar.result.total_files_unverified
    );
    assert_eq!(similar.result.total_groups, 1);
    assert!(similar.result.total_files_unverified >= 1);

    let junk = timed("system junk", || {
        engine.scan_system_junk_selected_root(library_id.clone(), Box::new(Quiet), &token)
    })
    .expect("System Junk finishes with a result");
    println!(
        "system junk: {} items, {:?}, cleanup offered {}",
        junk.items.len(),
        junk.coverage.terminal,
        junk.cleanup_available
    );
    assert!(!junk.items.is_empty());

    let dev = timed("dev junk", || {
        engine.scan_dev_junk_selected_root(library_id.clone(), None, Box::new(Quiet), &token)
    })
    .expect("Dev Junk finishes with a result");
    println!(
        "dev junk: {} items, {:?}",
        dev.items.len(),
        dev.coverage.terminal
    );

    let downloads_review = timed("downloads", || {
        engine.scan_downloads_selected_root(downloads_id.clone(), 30, Box::new(Quiet), &token)
    })
    .expect("Downloads finishes with a result");
    println!(
        "downloads: {} items, {:?}",
        downloads_review.items.len(),
        downloads_review.terminal
    );
    assert!(!downloads_review.items.is_empty());

    let threats = timed("malware (quick)", || {
        engine.scan_threats_selected_root(documents_id.clone(), FfiScanDepth::Quick, &token)
    })
    .expect("Malware finishes with a result");
    println!(
        "malware: {} threats, {} files, {:?}",
        threats.threats.len(),
        threats.files_scanned,
        threats.terminal
    );
    assert!(threats.threats.is_empty(), "no threat was planted");

    let security = timed("project security", || {
        engine.scan_project_security_selected_root(project_id.clone(), Box::new(Quiet), &token)
    })
    .expect("Project Security finishes with a result");
    println!(
        "project security: {} findings, {} files",
        security.findings.len(),
        security.scanned_files
    );
    assert!(!security.findings.is_empty(), "the planted key is found");
}
