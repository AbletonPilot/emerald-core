//! Duplicates accuracy on a realistic tree: every planted copy is found, nothing else is.
//! Decoys that a careless finder confuses with copies: equal sizes with other content, equal
//! first 64 KB with another tail, hard links (one file, two names), symbolic links, empty
//! files, and a folder that cannot be opened.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use emerald_core::scanner::DuplicateFinder;

/// Deterministic bytes: the same seed gives the same content.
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

fn write(path: &Path, bytes: &[u8]) -> PathBuf {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
    path.to_path_buf()
}

#[cfg(unix)]
#[test]
fn every_planted_duplicate_is_found_and_no_decoy_is() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let dir = |i: u64| {
        root.join(format!(
            "Area {}/Project {}/Assets {}",
            i % 7,
            i % 13,
            i % 5
        ))
    };
    let mut seed = 1_u64;
    let mut next = || {
        seed += 1;
        seed
    };

    // 1,500 unique files of 1–200 KB.
    for i in 0..1_500_u64 {
        let s = next();
        write(
            &dir(i).join(format!("unique-{i}.bin")),
            &content(s, 1_024 * (1 + (s % 200) as usize)),
        );
    }
    // 60 planted groups of 2–4 copies under different folders and names.
    let mut expected = BTreeSet::new();
    for g in 0..60_u64 {
        let s = next();
        let bytes = content(s, 1_024 * (20 + (s % 280) as usize));
        let copies = 2 + g % 3;
        let group: BTreeSet<PathBuf> = (0..copies)
            .map(|c| {
                write(
                    &dir(g * 3 + c).join(format!("copy {g}-{c} of report.pdf")),
                    &bytes,
                )
            })
            .collect();
        expected.insert(group);
    }
    // Decoys.
    for d in 0..30_u64 {
        let len = 1_024 * (10 + d as usize);
        write(
            &dir(d).join(format!("same-size-a-{d}.dat")),
            &content(next(), len),
        );
        write(
            &dir(d + 1).join(format!("same-size-b-{d}.dat")),
            &content(next(), len),
        );
    }
    for d in 0..20_u64 {
        let mut a = content(next(), 200 * 1_024);
        let mut b = a.clone();
        let tail = a.len() - 1;
        a[tail] ^= 0xFF;
        b[tail - 7] ^= 0x0F;
        write(&dir(d).join(format!("same-head-a-{d}.mov")), &a);
        write(&dir(d + 2).join(format!("same-head-b-{d}.mov")), &b);
    }
    for d in 0..10_u64 {
        let original = write(
            &dir(d).join(format!("linked-{d}.psd")),
            &content(next(), 64 * 1_024),
        );
        std::fs::hard_link(
            &original,
            dir(d + 3).join(format!("linked-other-name-{d}.psd")),
        )
        .unwrap();
    }
    let first_group = expected.iter().next().unwrap().clone();
    for (i, member) in first_group.iter().enumerate() {
        std::os::unix::fs::symlink(member, root.join(format!("shortcut-{i}"))).unwrap();
    }
    for e in 0..200 {
        write(&dir(e).join(format!("empty-{e}.txt")), &[]);
    }
    // A copy inside a folder that cannot be opened is not seen, and is said as unreadable.
    let locked = root.join("Locked");
    let hidden_copy_source = first_group.iter().next().unwrap();
    write(
        &locked.join("hidden copy.pdf"),
        &std::fs::read(hidden_copy_source).unwrap(),
    );
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();

    let started = Instant::now();
    let report = DuplicateFinder::new().find_duplicates_controlled(
        std::slice::from_ref(&root),
        1,
        &AtomicBool::new(false),
    );
    let elapsed = started.elapsed();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    let report = report.unwrap();

    let found: BTreeSet<BTreeSet<PathBuf>> = report
        .groups
        .iter()
        .map(|group| {
            group
                .paths
                .iter()
                .map(|p| p.canonicalize().unwrap())
                .collect()
        })
        .collect();
    println!(
        "duplicates accuracy: {} files seen, {} cheap fingerprints, {} full hashes, {} groups, {} unreadable, {:?}",
        report.metrics.files_seen,
        report.metrics.cheap_fingerprints,
        report.metrics.full_hashes,
        found.len(),
        report.metrics.files_unreadable,
        elapsed
    );
    assert_eq!(found, expected, "exactly the planted groups, no decoy");
    assert_eq!(
        report.metrics.files_unreadable, 1,
        "the locked folder is counted"
    );
}
