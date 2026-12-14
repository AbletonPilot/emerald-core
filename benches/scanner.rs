//! Baseline benchmarks for [`JunkDetector`] against a 1,000-file fixture.
//!
//! Run with `cargo bench --bench scanner` — criterion drops HTML reports
//! into `target/criterion/`. These are **baseline** numbers, not regression
//! thresholds; compare across commits via `cargo bench -- --save-baseline <name>`.

use std::fs;
use std::path::PathBuf;

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use emerald_core::scanner::JunkDetector;
use tempfile::TempDir;

/// Populate `dir` with `n` files spanning realistic junk shapes (cache, log,
/// DS_Store, regular data). Returns absolute paths. Files are left empty —
/// `JunkDetector::detect_category` is path-based and does not stat contents.
fn make_fixture(dir: &std::path::Path, n: usize) -> Vec<PathBuf> {
    let buckets: &[(&str, &str)] = &[
        ("Library/Caches/com.example.app", "cache.bin"),
        ("Library/Logs", "app.log"),
        ("Library/Application Support/com.example.app", ".DS_Store"),
        ("Documents/project/node_modules/pkg", "index.js"),
        ("Documents/project", "report.pdf"),
        ("Downloads", "installer.dmg"),
    ];

    let mut paths = Vec::with_capacity(n);
    for i in 0..n {
        let (subdir, base) = buckets[i % buckets.len()];
        let file_dir = dir
            .join(subdir)
            .join(format!("bucket-{}", i / buckets.len()));
        fs::create_dir_all(&file_dir).expect("fixture dir");
        let file = file_dir.join(format!("{base}-{i}"));
        fs::File::create(&file).expect("fixture file");
        paths.push(file);
    }
    paths
}

fn bench_detect_category(c: &mut Criterion) {
    let tmp = TempDir::new().expect("tempdir");
    let paths = make_fixture(tmp.path(), 1000);
    let detector = JunkDetector::new();

    let mut group = c.benchmark_group("junk_detector");
    group.throughput(Throughput::Elements(paths.len() as u64));
    group.bench_function(BenchmarkId::new("detect_category", "1000_files"), |b| {
        b.iter(|| {
            let mut classified = 0usize;
            for p in &paths {
                if detector.detect_category(p).is_some() {
                    classified += 1;
                }
            }
            criterion::black_box(classified)
        });
    });
    group.finish();
}

fn bench_is_protected(c: &mut Criterion) {
    let tmp = TempDir::new().expect("tempdir");
    let paths = make_fixture(tmp.path(), 1000);
    let detector = JunkDetector::new();

    let mut group = c.benchmark_group("junk_detector");
    group.throughput(Throughput::Elements(paths.len() as u64));
    group.bench_function(BenchmarkId::new("is_protected", "1000_files"), |b| {
        b.iter(|| {
            let mut protected = 0usize;
            for p in &paths {
                if detector.is_protected(p) {
                    protected += 1;
                }
            }
            criterion::black_box(protected)
        });
    });
    group.finish();
}

criterion_group!(benches, bench_detect_category, bench_is_protected);
criterion_main!(benches);
