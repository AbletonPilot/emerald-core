//! Baseline benchmarks for [`DuplicateFinder`] over 1,000 fixture files.
//!
//! Two scenarios: (1) **cold** — every file has a unique size (fast path out
//! of the size-group bloom filter), (2) **warm** — many files share a size,
//! forcing the hash-based second pass.

use std::fs;
use std::io::Write;
use std::path::PathBuf;

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use emerald_core::scanner::DuplicateFinder;
use tempfile::TempDir;

const FILE_COUNT: usize = 1000;
const MIN_SIZE: u64 = 16;

fn write_file(path: &std::path::Path, payload: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("mkdir");
    }
    let mut f = fs::File::create(path).expect("create");
    f.write_all(payload).expect("write");
}

/// 1,000 unique files. Each carries a distinct size so size-grouping filters
/// everything out before hashing. Exercises the cold walk path.
fn make_unique_fixture(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut paths = Vec::with_capacity(FILE_COUNT);
    for i in 0..FILE_COUNT {
        let size = MIN_SIZE as usize + i; // distinct size per file
        let payload = vec![(i & 0xff) as u8; size];
        let path = dir.join(format!("unique/{i}.bin"));
        write_file(&path, &payload);
        paths.push(path);
    }
    paths
}

/// 1,000 files in 100 duplicate groups of 10. Within each group all files
/// share the exact same bytes, so size-grouping promotes them and the hash
/// phase must confirm. Exercises the hot duplicate path.
fn make_duplicate_fixture(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut paths = Vec::with_capacity(FILE_COUNT);
    for group in 0..100 {
        let payload: Vec<u8> = (0..(MIN_SIZE as usize + group))
            .map(|b| ((group * 31 + b) & 0xff) as u8)
            .collect();
        for copy in 0..10 {
            let path = dir.join(format!("dup/{group}/{copy}.bin"));
            write_file(&path, &payload);
            paths.push(path);
        }
    }
    paths
}

fn bench_unique(c: &mut Criterion) {
    let tmp = TempDir::new().expect("tempdir");
    let paths = make_unique_fixture(tmp.path());

    let mut group = c.benchmark_group("duplicate_finder");
    group.throughput(Throughput::Elements(paths.len() as u64));
    group.sample_size(20);
    group.bench_function(BenchmarkId::new("find_duplicates", "unique_1000"), |b| {
        b.iter(|| {
            let finder = DuplicateFinder::new();
            let out = finder.find_duplicates(&paths, MIN_SIZE).expect("scan");
            criterion::black_box(out)
        });
    });
    group.finish();
}

fn bench_duplicates(c: &mut Criterion) {
    let tmp = TempDir::new().expect("tempdir");
    let paths = make_duplicate_fixture(tmp.path());

    let mut group = c.benchmark_group("duplicate_finder");
    group.throughput(Throughput::Elements(paths.len() as u64));
    group.sample_size(20);
    group.bench_function(
        BenchmarkId::new("find_duplicates", "100_groups_of_10"),
        |b| {
            b.iter(|| {
                let finder = DuplicateFinder::new();
                let out = finder.find_duplicates(&paths, MIN_SIZE).expect("scan");
                criterion::black_box(out)
            });
        },
    );
    group.finish();
}

criterion_group!(benches, bench_unique, bench_duplicates);
criterion_main!(benches);
