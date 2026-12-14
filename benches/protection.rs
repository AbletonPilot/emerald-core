//! Baseline benchmarks for the bounded product protection pipeline over 1,000 fixtures.
//!
//! The injected runner disables Gatekeeper and rejects legacy unbounded command
//! calls, keeping the benchmark hermetic while exercising the same candidate
//! collector and typed budget path as shipped scans.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use emerald_core::protection::scanner::ScanBudget;
use emerald_core::protection::MalwareScanner;
use emerald_core::utils::{CommandOutput, CommandRunner};
use tempfile::TempDir;

const APP_COUNT: usize = 1000;
const EXE_BYTES: usize = 4096;

#[derive(Debug)]
struct HermeticProtectionRunner;

impl CommandRunner for HermeticProtectionRunner {
    fn run(&self, _: &str, _: &[&str]) -> std::io::Result<CommandOutput> {
        panic!("bounded benchmark must not use legacy unbounded commands")
    }

    fn run_controlled(
        &self,
        program: &str,
        args: &[&str],
        _: Duration,
        _: &dyn Fn() -> bool,
    ) -> std::io::Result<CommandOutput> {
        let gatekeeper_status = program == "spctl" && args == ["--status"];
        Ok(CommandOutput {
            status_code: Some(0),
            success: true,
            stdout: if gatekeeper_status {
                b"assessments disabled\n".to_vec()
            } else {
                Vec::new()
            },
            stderr: Vec::new(),
        })
    }
}

/// Build 1,000 minimal `.app` bundles, each with a tiny executable of pseudo-
/// random (but deterministic) bytes so entropy varies across bundles.
fn make_app_fixture(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut paths = Vec::with_capacity(APP_COUNT);
    for i in 0..APP_COUNT {
        let app = dir.join(format!("FakeApp{i:04}.app"));
        let macos = app.join("Contents/MacOS");
        fs::create_dir_all(&macos).expect("mkdir");

        let plist = app.join("Contents/Info.plist");
        let exe_name = format!("FakeApp{i:04}");
        let plist_body = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
             \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\"><dict>\n\
             <key>CFBundleExecutable</key><string>{exe_name}</string>\n\
             </dict></plist>"
        );
        fs::write(&plist, plist_body).expect("plist");

        let exe_path = macos.join(&exe_name);
        let mut exe = fs::File::create(&exe_path).expect("exe");
        let seed = (i as u32).wrapping_mul(2_654_435_761);
        let bytes: Vec<u8> = (0..EXE_BYTES)
            .map(|b| ((seed.wrapping_add(b as u32)) & 0xff) as u8)
            .collect();
        exe.write_all(&bytes).expect("exe bytes");

        paths.push(app);
    }
    paths
}

fn bench_scan_paths(c: &mut Criterion) {
    let tmp = TempDir::new().expect("tempdir");
    let apps = make_app_fixture(tmp.path());
    let roots = vec![tmp.path().to_path_buf()];

    let scanner = MalwareScanner::with_runner(Arc::new(HermeticProtectionRunner));
    let budget = ScanBudget {
        max_depth: 4,
        ..ScanBudget::balanced()
    };

    let mut group = c.benchmark_group("bounded_protection");
    group.throughput(Throughput::Elements(apps.len() as u64));
    group.sample_size(20);
    group.bench_function(BenchmarkId::new("scan_paths", "1000_app_bundles"), |b| {
        b.iter(|| {
            let result = scanner
                .scan_paths_with_budget(&roots, budget)
                .expect("bounded fixture scan");
            criterion::black_box(result)
        });
    });
    group.finish();
}

criterion_group!(benches, bench_scan_paths);
criterion_main!(benches);
