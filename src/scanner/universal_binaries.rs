//! Detect **universal (fat) Mach-O binaries** that still carry a
//! foreign-architecture slice, and reclaim the wasted space by thinning them
//! down to the architecture this machine actually runs.
//!
//! On an Apple-Silicon Mac, a universal app binary ships both `arm64` (used) and
//! `x86_64` (dead weight). The reverse is true on Intel. Stripping the slice the
//! host can never execute reclaims real disk space without changing behavior.
//!
//! ## Why this is dangerous, and how we contain it
//!
//! `lipo -remove` rewrites the Mach-O, which **invalidates its code signature**
//! and is **not reversible in place**. A careless implementation can brick a
//! paid user's apps. Every mutation here is therefore wrapped in hard guards:
//!
//! 1. **Host-architecture guard.** We only ever remove slices whose CPU type is
//!    *not* the host's. The host's own slice (and any same-CPU-type variant such
//!    as `arm64e` alongside `arm64`) is always kept. A binary that contains *no*
//!    host-compatible slice is left untouched — thinning it would make it
//!    unrunnable.
//! 2. **Protected-path guard (symlink-safe).** The path is `canonicalize`d
//!    first, then [`Cleaner::is_protected_path`](crate::cleaner::Cleaner::is_protected_path)
//!    is checked on the *resolved* path — so a parent component (`Contents`,
//!    `MacOS`) that is a symlink redirecting at `/System`/`/usr` is caught, not
//!    just a string-prefix match. All mutation then targets the canonical path.
//! 3. **Hardened-runtime skip.** Apps that opt into the hardened runtime /
//!    library validation are skipped: an ad-hoc signature can't satisfy their
//!    code requirements, so re-signing would make them un-launchable.
//! 4. **Transactional + verified.** lipo writes only inside an Emerald-owned
//!    0700 workspace. The native slice and ad-hoc signature are verified before
//!    an identity-bound atomic replacement, then the committed metadata and
//!    enclosing app signature are verified. The original is never put in Trash;
//!    the exact original filesystem object becomes a sibling rollback artifact
//!    and is removed only after verification succeeds.
//! 5. **Dry-run by default.** Scanning never mutates; callers must explicitly opt
//!    into thinning. lipo/codesign run under a wall-clock timeout.
//! 6. **TOCTOU re-check.** The resolved binary is re-analyzed immediately before
//!    mutation, so a file that changed since the scan is skipped, not corrupted.
//!
//! ## Scope
//!
//! Only an app bundle's **main executable** (`Contents/MacOS/<CFBundleExecutable>`)
//! is considered. Nested frameworks, helpers, and loose dylibs are intentionally
//! out of scope: thinning and re-signing nested signed code is far more likely to
//! break an app, so it is deferred to a future, separately-reviewed pass.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tracing::{info, warn};
use walkdir::WalkDir;

use crate::utils::{CommandRunner, SystemCommandRunner};

// --- Mach-O fat (universal) binary constants (mach-o/fat.h, machine.h) ---

/// Fat header magic, stored big-endian on disk (`CA FE BA BE`).
const FAT_MAGIC: u32 = 0xcafe_babe;
/// 64-bit fat header magic (`CA FE BA BF`).
const FAT_MAGIC_64: u32 = 0xcafe_babf;
const LIPO_PATH: &str = "/usr/bin/lipo";
const CODESIGN_PATH: &str = "/usr/bin/codesign";
const DITTO_PATH: &str = "/usr/bin/ditto";
const MH_MAGIC: u32 = 0xfeed_face;
const MH_CIGAM: u32 = 0xcefa_edfe;
const MH_MAGIC_64: u32 = 0xfeed_facf;
const MH_CIGAM_64: u32 = 0xcffa_edfe;

const CPU_ARCH_ABI64: i32 = 0x0100_0000;
const CPU_TYPE_X86: i32 = 7;
const CPU_TYPE_ARM: i32 = 12;
const CPU_TYPE_X86_64: i32 = CPU_TYPE_X86 | CPU_ARCH_ABI64; // 0x01000007
const CPU_TYPE_ARM64: i32 = CPU_TYPE_ARM | CPU_ARCH_ABI64; // 0x0100000c

/// Capability/feature bits live in the high byte of `cpusubtype`; mask them off
/// to read the base subtype (`CPU_SUBTYPE_MASK = 0xff000000`).
const CPU_SUBTYPE_MASK: i32 = 0x00ff_ffff;
const CPU_SUBTYPE_ARM64E: i32 = 2;
const CPU_SUBTYPE_X86_64_H: i32 = 8;

/// Sanity cap on the number of slices. A real universal binary has a handful;
/// this also disambiguates a Java `.class` file (which shares the `0xCAFEBABE`
/// magic but stores its class-file version where `nfat_arch` would be — always
/// well above this cap).
const MAX_FAT_ARCHES: u32 = 16;

/// Bytes read from the head of a candidate file to inspect its fat header.
/// 8-byte header + 16 × 32-byte 64-bit arch entries = 520; round up.
const FAT_HEADER_READ_BYTES: u64 = 4096;

/// Wall-clock caps for the external mutation tools. `lipo` rewrites the binary
/// and `codesign` re-seals the bundle; both are local (no network) and normally
/// finish in seconds, but a huge bundle on contended storage could stall — the
/// cap turns a stall into a per-binary error instead of a frozen scan.
const LIPO_TIMEOUT: Duration = Duration::from_secs(120);
const CODESIGN_TIMEOUT: Duration = Duration::from_secs(120);

/// One architecture slice within a universal binary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchSlice {
    /// `lipo`-compatible architecture name (e.g. `x86_64`, `arm64`, `arm64e`).
    pub arch: String,
    /// Mach-O `cputype`.
    pub cputype: i32,
    /// Byte size of this slice on disk.
    pub size: u64,
}

/// A universal binary with at least one removable (non-host) slice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UniversalBinary {
    /// Path to the Mach-O executable.
    pub path: PathBuf,
    /// Containing app bundle name (or the file name if not inside an app).
    pub app_name: String,
    /// Current on-disk size of the whole fat file.
    pub total_size: u64,
    /// Bytes that thinning would reclaim (sum of removable slice sizes).
    pub reclaimable: u64,
    /// Every architecture present, in file order.
    pub archs: Vec<String>,
    /// The non-host architectures `thin` would remove.
    pub removable_archs: Vec<String>,
    /// `false` when the enclosing app opts into the hardened runtime (or library
    /// validation): an ad-hoc signature can't satisfy its code requirements, so
    /// [`UniversalBinaryScanner::thin`] skips it (see
    /// [`signature_allows_transform`]).
    /// Populated by the scan so callers can exclude these from the reclaimable
    /// total and from selection instead of surfacing them only as thin-time skips.
    pub thinnable: bool,
}

/// Aggregate result of a universal-binary scan.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UniversalScanResult {
    /// Universal binaries with reclaimable foreign slices.
    pub binaries: Vec<UniversalBinary>,
    /// Total reclaimable bytes across all `binaries`.
    pub total_reclaimable: u64,
}

/// Outcome of a thinning pass. `thinned` counts binaries **actually** slimmed
/// (or, in a dry run, the count that would be); `errors` carries one
/// human-readable message per binary that failed a guard or a step.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UniversalThinOutcome {
    /// Bytes reclaimed by completed transforms.
    pub bytes_reclaimed: u64,
    /// Number of binaries thinned.
    pub thinned: u64,
    /// Per-binary failures, `"<path>: <reason>"`.
    pub errors: Vec<String>,
}

/// Scanner + thinner for universal Mach-O binaries.
pub struct UniversalBinaryScanner {
    runner: Arc<dyn CommandRunner>,
}

impl Default for UniversalBinaryScanner {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for UniversalBinaryScanner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UniversalBinaryScanner")
            .field("runner", &"<CommandRunner>")
            .finish()
    }
}

impl UniversalBinaryScanner {
    /// Construct with the production [`SystemCommandRunner`].
    #[must_use]
    pub fn new() -> Self {
        Self::with_runner(Arc::new(SystemCommandRunner::new()))
    }

    /// Construct with a caller-supplied runner (tests inject a mock for
    /// `lipo` / `codesign`).
    #[must_use]
    pub fn with_runner(runner: Arc<dyn CommandRunner>) -> Self {
        Self { runner }
    }

    /// Scan the standard application directories (`/Applications`,
    /// `~/Applications`) for thinnable universal binaries.
    pub fn scan(&self) -> UniversalScanResult {
        self.scan_paths(&default_app_roots())
    }

    /// Scan the given roots for app bundles whose main executable is a universal
    /// binary with a removable foreign slice. Read-only.
    pub fn scan_paths(&self, roots: &[PathBuf]) -> UniversalScanResult {
        let executables = collect_app_main_executables(roots);
        info!(
            "Universal-binary scan: inspecting {} app executable(s)",
            executables.len()
        );

        let mut binaries: Vec<UniversalBinary> = executables
            .into_iter()
            .filter_map(|(app_name, exec)| analyze_binary(&app_name, &exec))
            .collect();

        // Probe the code signature of each candidate (a subprocess per app) so we
        // can mark hardened-runtime apps as non-thinnable HERE rather than only
        // discovering it at thin time. This keeps `total_reclaimable` honest and
        // lets the client exclude them from selection. The thinner re-checks the
        // same guard, so a stale/mislabeled flag can never cause a bad mutation.
        for binary in &mut binaries {
            let sign_target = enclosing_app_bundle(&binary.path);
            let target = sign_target.as_deref().unwrap_or(binary.path.as_path());
            binary.thinnable = target
                .to_str()
                .and_then(|target| signature_allows_transform(self.runner.as_ref(), target).ok())
                .unwrap_or(false);
        }
        binaries.sort_by_key(|b| std::cmp::Reverse(b.reclaimable));

        // Only thinnable binaries contribute to the reclaimable total: a
        // hardened-runtime app is listed for transparency but its slice can't
        // actually be reclaimed.
        let total_reclaimable = binaries
            .iter()
            .filter(|b| b.thinnable)
            .map(|b| b.reclaimable)
            .sum();
        let thinnable_count = binaries.iter().filter(|b| b.thinnable).count();
        info!(
            "Universal-binary scan: {} universal binary(ies) ({} thinnable), {} reclaimable",
            binaries.len(),
            thinnable_count,
            crate::utils::format_bytes(total_reclaimable)
        );
        UniversalScanResult {
            binaries,
            total_reclaimable,
        }
    }

    /// Thin each target down to its host-compatible slice(s). `dry_run` reports
    /// the would-be reclaim without touching anything. Never panics; every
    /// failure is captured as a per-target error and the rest continue.
    pub fn thin(&self, targets: &[UniversalBinary], dry_run: bool) -> UniversalThinOutcome {
        let mut outcome = UniversalThinOutcome::default();
        let cleaner = crate::cleaner::Cleaner::new();
        let runner = self.runner.as_ref();

        for target in targets {
            if dry_run {
                info!(
                    "[DRY RUN] Would thin {:?}, reclaiming {}",
                    target.path,
                    crate::utils::format_bytes(target.reclaimable)
                );
                outcome.bytes_reclaimed += target.reclaimable;
                outcome.thinned += 1;
                continue;
            }
            match thin_one(runner, &cleaner, &target.path) {
                Ok(reclaimed) => {
                    outcome.bytes_reclaimed += reclaimed;
                    outcome.thinned += 1;
                    info!(
                        "Transactionally thinned {:?}, reclaimed {}",
                        target.path,
                        crate::utils::format_bytes(reclaimed)
                    );
                }
                Err(e) => {
                    warn!("Failed to thin {:?}: {}", target.path, e);
                    outcome
                        .errors
                        .push(format!("{}: {e}", target.path.display()));
                }
            }
        }

        info!(
            "Universal-binary thin: {} thinned, {} failed, reclaimable {}",
            outcome.thinned,
            outcome.errors.len(),
            crate::utils::format_bytes(outcome.bytes_reclaimed)
        );
        outcome
    }
}

/// Standard roots that contain user-removable app bundles.
fn default_app_roots() -> Vec<PathBuf> {
    let mut roots = vec![PathBuf::from("/Applications")];
    if let Some(home) = crate::home_dir() {
        roots.push(home.join("Applications"));
    }
    roots
}

/// Collect `(app_name, main_executable_path)` for every top-level `.app` under
/// `roots`. Nested apps (helpers embedded in another `.app`) are skipped — their
/// containing app is the unit we reason about.
fn collect_app_main_executables(roots: &[PathBuf]) -> Vec<(String, PathBuf)> {
    let app_ext = std::ffi::OsStr::new("app");
    let mut out = Vec::new();

    for root in roots {
        if !root.exists() {
            continue;
        }
        for entry in WalkDir::new(root)
            .max_depth(4)
            .follow_links(false)
            .into_iter()
            .filter_map(Result::ok)
        {
            let p = entry.path();
            if p.extension() != Some(app_ext) {
                continue;
            }
            // Skip nested .app bundles (e.g. Foo.app/Contents/.../Bar.app).
            if p.ancestors()
                .skip(1)
                .any(|a| a.extension() == Some(app_ext))
            {
                continue;
            }
            if let Some(exec) = main_executable_of(p) {
                let app_name = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("unknown.app")
                    .to_string();
                out.push((app_name, exec));
            }
        }
    }
    out
}

/// Resolve an app bundle's main executable from `CFBundleExecutable`, falling
/// back to the lone file in `Contents/MacOS` when the plist is unreadable.
fn main_executable_of(app: &Path) -> Option<PathBuf> {
    let macos_dir = app.join("Contents/MacOS");
    let info_plist = app.join("Contents/Info.plist");

    if let Some(name) = crate::utils::plist::read_plist_key(&info_plist, "CFBundleExecutable") {
        let exec = macos_dir.join(name.trim());
        if exec.is_file() {
            return Some(exec);
        }
    }

    // Fallback: a single regular file under Contents/MacOS.
    let mut files = std::fs::read_dir(&macos_dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file());
    let first = files.next()?;
    if files.next().is_none() {
        Some(first)
    } else {
        None
    }
}

/// Analyze a single executable; returns `Some` only when it is a universal
/// binary that (a) contains a host-compatible slice and (b) has at least one
/// removable foreign slice.
fn analyze_binary(app_name: &str, exec: &Path) -> Option<UniversalBinary> {
    let head = read_head(exec, FAT_HEADER_READ_BYTES)?;
    let slices = parse_fat_slices(&head)?;

    let host = host_cputype();
    // Never touch a binary with no slice the host can run.
    if host == 0 || !slices.iter().any(|s| s.cputype == host) {
        return None;
    }

    // Only slices with a recognized CPU type are removable: their `arch` name is
    // a valid `lipo -remove` argument. An exotic/unknown foreign slice is left in
    // place (passing "cpu:0x.." to lipo would fail the whole thin).
    let removable: Vec<&ArchSlice> = slices
        .iter()
        .filter(|s| s.cputype != host && is_known_cputype(s.cputype))
        .collect();
    if removable.is_empty() {
        return None;
    }

    let total_size = std::fs::metadata(exec).ok()?.len();
    let reclaimable = removable.iter().map(|s| s.size).sum();

    Some(UniversalBinary {
        path: exec.to_path_buf(),
        app_name: app_name.to_string(),
        total_size,
        reclaimable,
        archs: slices.iter().map(|s| s.arch.clone()).collect(),
        removable_archs: removable.iter().map(|s| s.arch.clone()).collect(),
        // Candidate default: the scan refines this by probing the code signature
        // (see `scan_paths`). `analyze_binary` alone parses only the Mach-O header
        // and can't know about the hardened runtime.
        thinnable: true,
    })
}

/// Read up to `max` bytes from the start of `path`.
fn read_head(path: &Path, max: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(max).read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// CPU type this process runs as, or `0` for an unhandled host.
fn host_cputype() -> i32 {
    match std::env::consts::ARCH {
        "aarch64" => CPU_TYPE_ARM64,
        "x86_64" => CPU_TYPE_X86_64,
        _ => 0,
    }
}

fn be_u32(b: &[u8], off: usize) -> Option<u32> {
    b.get(off..off + 4)
        .map(|s| u32::from_be_bytes(s.try_into().unwrap()))
}

fn be_i32(b: &[u8], off: usize) -> Option<i32> {
    b.get(off..off + 4)
        .map(|s| i32::from_be_bytes(s.try_into().unwrap()))
}

fn be_u64(b: &[u8], off: usize) -> Option<u64> {
    b.get(off..off + 8)
        .map(|s| u64::from_be_bytes(s.try_into().unwrap()))
}

/// Parse the slice table from a fat-header byte prefix. Returns `None` for any
/// non-fat input (thin Mach-O, Java `.class`, truncated header, bogus counts).
fn parse_fat_slices(bytes: &[u8]) -> Option<Vec<ArchSlice>> {
    let magic = be_u32(bytes, 0)?;
    let is_64 = match magic {
        FAT_MAGIC => false,
        FAT_MAGIC_64 => true,
        _ => return None,
    };
    let nfat = be_u32(bytes, 4)?;
    if nfat == 0 || nfat > MAX_FAT_ARCHES {
        return None;
    }

    // 32-bit: cputype, cpusubtype, offset, size, align (5 × u32 = 20).
    // 64-bit: cputype, cpusubtype, offset(u64), size(u64), align, reserved (32).
    let entry_size = if is_64 { 32 } else { 20 };
    let mut slices = Vec::with_capacity(nfat as usize);
    for i in 0..nfat as usize {
        let base = 8 + i * entry_size;
        let cputype = be_i32(bytes, base)?;
        let cpusubtype = be_i32(bytes, base + 4)?;
        let size = if is_64 {
            be_u64(bytes, base + 16)?
        } else {
            u64::from(be_u32(bytes, base + 12)?)
        };
        slices.push(ArchSlice {
            arch: arch_name(cputype, cpusubtype),
            cputype,
            size,
        });
    }

    // Require at least one recognized CPU type, else this isn't a Mach-O fat we
    // should reason about (belt-and-suspenders against the `0xCAFEBABE` clash).
    if !slices.iter().any(|s| is_known_cputype(s.cputype)) {
        return None;
    }
    Some(slices)
}

fn is_known_cputype(cputype: i32) -> bool {
    matches!(
        cputype,
        CPU_TYPE_X86_64 | CPU_TYPE_ARM64 | CPU_TYPE_X86 | CPU_TYPE_ARM
    )
}

/// Map a `(cputype, cpusubtype)` pair to a `lipo`-compatible architecture name.
fn arch_name(cputype: i32, cpusubtype: i32) -> String {
    let sub = cpusubtype & CPU_SUBTYPE_MASK;
    match cputype {
        CPU_TYPE_X86_64 if sub == CPU_SUBTYPE_X86_64_H => "x86_64h".to_string(),
        CPU_TYPE_X86_64 => "x86_64".to_string(),
        CPU_TYPE_ARM64 if sub == CPU_SUBTYPE_ARM64E => "arm64e".to_string(),
        CPU_TYPE_ARM64 => "arm64".to_string(),
        CPU_TYPE_X86 => "i386".to_string(),
        CPU_TYPE_ARM => "arm".to_string(),
        other => format!("cpu:{other:#010x}"),
    }
}

/// Validate that a completed lipo output still contains a slice executable on
/// this host and contains no foreign CPU type. This gate runs before the
/// original path can be replaced.
fn validate_native_output(path: &Path) -> Result<(), String> {
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| format!("could not stat lipo output: {error}"))?;
    if !metadata.is_file() {
        return Err("lipo output is not a regular file".into());
    }
    let bytes = read_head(path, FAT_HEADER_READ_BYTES)
        .ok_or_else(|| "could not read lipo output".to_string())?;
    let host = host_cputype();
    if host == 0 {
        return Err("unsupported host architecture".into());
    }

    if let Some(slices) = parse_fat_slices(&bytes) {
        if slices.iter().all(|slice| slice.cputype == host) {
            return Ok(());
        }
        return Err("lipo output retained a foreign architecture".into());
    }

    let magic = be_u32(&bytes, 0).ok_or_else(|| "truncated Mach-O output".to_string())?;
    let cputype_bytes: [u8; 4] = bytes
        .get(4..8)
        .ok_or_else(|| "truncated Mach-O output".to_string())?
        .try_into()
        .unwrap();
    let cputype = match magic {
        MH_MAGIC | MH_MAGIC_64 => i32::from_be_bytes(cputype_bytes),
        MH_CIGAM | MH_CIGAM_64 => i32::from_le_bytes(cputype_bytes),
        _ => return Err("lipo output is not a Mach-O binary".into()),
    };
    if cputype != host {
        return Err("lipo output has no native architecture".into());
    }
    Ok(())
}

fn create_transform_workspace(parent: &Path) -> Result<tempfile::TempDir, String> {
    let workspace = tempfile::Builder::new()
        .prefix(".emerald-thin-")
        .tempdir_in(parent)
        .map_err(|error| format!("could not create transform workspace: {error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(workspace.path(), std::fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("could not secure transform workspace: {error}"))?;
    }
    Ok(workspace)
}

enum StagedTransform {
    Bundle(tempfile::TempDir),
    Binary(tempfile::NamedTempFile),
}

impl StagedTransform {
    fn path(&self) -> &Path {
        match self {
            Self::Bundle(stage) => stage.path(),
            Self::Binary(stage) => stage.path(),
        }
    }

    /// Disable RAII cleanup only when the next operation is the native atomic
    /// exchange. From this point every error path must ask the mutation
    /// authority to delete only an exact staged tree or retain it for recovery.
    fn persist(self) -> Result<PathBuf, String> {
        match self {
            Self::Bundle(stage) => Ok(stage.keep()),
            Self::Binary(stage) => stage
                .keep()
                .map(|(_, path)| path)
                .map_err(|error| format!("could not persist staged binary: {}", error.error)),
        }
    }
}

/// Create an RAII sibling directory owned by this transaction. It remains
/// auto-cleaning until all staging/signature/tree checks have succeeded.
fn create_staged_bundle(parent: &Path) -> Result<StagedTransform, String> {
    let staged = tempfile::Builder::new()
        .prefix(".emerald-transform-")
        .tempdir_in(parent)
        .map_err(|error| format!("could not create staged bundle: {error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(staged.path(), std::fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("could not secure staged bundle: {error}"))?;
    }
    Ok(StagedTransform::Bundle(staged))
}

fn create_staged_binary(parent: &Path) -> Result<StagedTransform, String> {
    let staged = tempfile::Builder::new()
        .prefix(".emerald-transform-")
        .tempfile_in(parent)
        .map_err(|error| format!("could not create staged binary: {error}"))?;
    Ok(StagedTransform::Binary(staged))
}

#[cfg(unix)]
#[derive(Clone, Copy)]
struct TransformMetadata {
    mode: u32,
    uid: u32,
    gid: u32,
}

#[cfg(unix)]
fn capture_transform_metadata(metadata: &std::fs::Metadata) -> TransformMetadata {
    use std::os::unix::fs::MetadataExt;
    TransformMetadata {
        mode: metadata.mode() & 0o7777,
        uid: metadata.uid(),
        gid: metadata.gid(),
    }
}

#[cfg(unix)]
fn apply_transform_metadata(path: &Path, expected: TransformMetadata) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(expected.mode))
        .map_err(|error| format!("could not preserve output permissions: {error}"))
}

#[cfg(unix)]
fn verify_transform_metadata(path: &Path, expected: TransformMetadata) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let current = std::fs::symlink_metadata(path)
        .map_err(|error| format!("could not verify committed metadata: {error}"))?;
    if current.mode() & 0o7777 != expected.mode
        || current.uid() != expected.uid
        || current.gid() != expected.gid
    {
        return Err("committed binary metadata differs from the approved original".into());
    }
    Ok(())
}

fn require_command_success(
    runner: &dyn CommandRunner,
    program: &str,
    args: &[&str],
    timeout: Duration,
    context: &str,
) -> Result<(), String> {
    let output = runner
        .run_with_timeout(program, args, timeout)
        .map_err(|error| format!("{context} failed to run: {error}"))?;
    if !output.success {
        return Err(format!("{context} failed: {}", output.stderr_str().trim()));
    }
    Ok(())
}

/// Thin a single binary. Returns reclaimed bytes on success. All guards live
/// here so both the public `thin` and any future caller share them.
fn thin_one(
    runner: &dyn CommandRunner,
    cleaner: &crate::cleaner::Cleaner,
    path: &Path,
) -> Result<u64, String> {
    thin_one_with_preparation_hook(runner, cleaner, path, |_| {})
}

fn thin_one_with_preparation_hook<F>(
    runner: &dyn CommandRunner,
    cleaner: &crate::cleaner::Cleaner,
    path: &Path,
    before_prepare: F,
) -> Result<u64, String>
where
    F: FnOnce(&Path),
{
    // Resolve symlinks UP FRONT. A parent component (e.g. `Contents` or `MacOS`)
    // could itself be a symlink pointing at a protected/system app; checking the
    // raw string path would miss that. We canonicalize, re-check `is_protected`
    // on the resolved path, and operate exclusively on the canonical path.
    let canonical = path
        .canonicalize()
        .map_err(|e| format!("cannot resolve path: {e}"))?;

    if cleaner.is_protected_path(&canonical) {
        return Err("protected system path".to_string());
    }

    // After canonicalization the final component is the real file (no symlink);
    // it must be a regular file.
    let meta = std::fs::symlink_metadata(&canonical).map_err(|e| format!("cannot stat: {e}"))?;
    if !meta.is_file() {
        return Err("not a regular file".to_string());
    }

    // TOCTOU re-check: re-analyze the resolved file as it is NOW, right before
    // mutating.
    let app_name = canonical
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string();
    let fresh = analyze_binary(&app_name, &canonical)
        .ok_or_else(|| "no longer a thinnable universal binary".to_string())?;
    if fresh.removable_archs.is_empty() {
        return Err("no removable architecture".to_string());
    }

    // An app transform stages, signs, verifies, and exchanges the whole bundle.
    // A bare Mach-O follows the same exchange protocol for its single file.
    let bundle = enclosing_app_bundle(&canonical);
    let transform_target = bundle.as_deref().unwrap_or(canonical.as_path());
    let transform_target_str = transform_target.to_str().ok_or("non-UTF8 target path")?;
    let executable_relative = bundle
        .as_deref()
        .map(|bundle| {
            canonical
                .strip_prefix(bundle)
                .map(Path::to_path_buf)
                .map_err(|_| "executable escaped enclosing bundle")
        })
        .transpose()?;

    // Refuse hardened-runtime / library-validation apps: an ad-hoc signature
    // cannot satisfy their code requirements, so macOS would refuse to launch
    // them after thinning. Skipping leaves the app fully intact and working.
    if !signature_allows_transform(runner, transform_target_str)? {
        return Err("uses hardened runtime; thinning would break launch (skipped)".to_string());
    }

    let parent = transform_target
        .parent()
        .ok_or("transform target has no parent directory")?;
    let scope =
        crate::cleaner::MutationScope::confined_to(parent).map_err(|error| error.to_string())?;
    let authority = crate::cleaner::MutationAuthority::new();
    let original_tree = crate::cleaner::TransformTreeIdentity::capture(transform_target)
        .map_err(|error| format!("could not capture original tree identity: {error}"))?;
    // Capture the exact original before lipo can run. The plan is deliberately
    // preflight-only: it provides identity authority, never delete authority.
    let original_identity = authority
        .prepare(
            &[
                crate::cleaner::MutationCandidate::from_path(transform_target)
                    .map_err(|error| error.to_string())?,
            ],
            crate::cleaner::MutationOperation::PermanentDelete,
            scope.clone(),
        )
        .map_err(|error| format!("could not capture original identity: {error}"))?;

    #[cfg(unix)]
    let approved_metadata = capture_transform_metadata(&meta);
    let staged = if let Some(bundle) = bundle.as_deref() {
        let staged = create_staged_bundle(parent)?;
        let staged_str = staged
            .path()
            .to_str()
            .ok_or("non-UTF8 staged bundle path")?;
        require_command_success(
            runner,
            DITTO_PATH,
            &[transform_target_str, staged_str],
            LIPO_TIMEOUT,
            "bundle staging",
        )?;
        debug_assert_eq!(bundle, transform_target);
        staged
    } else {
        create_staged_binary(parent)?
    };
    let staged_target = staged.path();
    let staged_executable = if let Some(relative) = executable_relative.as_deref() {
        staged_target.join(relative)
    } else {
        staged_target.to_path_buf()
    };

    let workspace = create_transform_workspace(parent)?;
    let output = workspace.path().join("native-output");
    let output_str = output.to_str().ok_or("non-UTF8 temp path")?;
    let staged_executable_str = staged_executable
        .to_str()
        .ok_or("non-UTF8 staged executable path")?;
    let staged_target_str = staged_target
        .to_str()
        .ok_or("non-UTF8 staged target path")?;
    let mut args: Vec<&str> = vec![staged_executable_str];
    for arch in &fresh.removable_archs {
        args.push("-remove");
        args.push(arch);
    }
    args.push("-output");
    args.push(output_str);

    let lipo = runner
        .run_with_timeout(LIPO_PATH, &args, LIPO_TIMEOUT)
        .map_err(|e| format!("lipo failed to run: {e}"))?;
    if !lipo.success {
        return Err(format!("lipo error: {}", lipo.stderr_str().trim()));
    }
    validate_native_output(&output)?;
    #[cfg(unix)]
    apply_transform_metadata(&output, approved_metadata)?;

    std::fs::copy(&output, &staged_executable)
        .map_err(|error| format!("could not install native slice in staged target: {error}"))?;
    #[cfg(unix)]
    apply_transform_metadata(&staged_executable, approved_metadata)?;

    let sign_args: Vec<&str> = if bundle.is_some() {
        vec!["--force", "--deep", "--sign", "-", staged_target_str]
    } else {
        vec!["--force", "--sign", "-", staged_target_str]
    };
    let verify_args: Vec<&str> = if bundle.is_some() {
        vec!["--verify", "--deep", "--strict", staged_target_str]
    } else {
        vec!["--verify", "--strict", staged_target_str]
    };
    let staged_result = require_command_success(
        runner,
        CODESIGN_PATH,
        &sign_args,
        CODESIGN_TIMEOUT,
        "staged target signing",
    )
    .and_then(|()| {
        require_command_success(
            runner,
            CODESIGN_PATH,
            &verify_args,
            CODESIGN_TIMEOUT,
            "staged target signature verification",
        )
    })
    .and_then(|()| validate_native_output(&staged_executable));
    staged_result?;

    let staged_tree = crate::cleaner::TransformTreeIdentity::capture(staged_target)
        .map_err(|error| format!("could not capture staged tree identity: {error}"))?;
    before_prepare(staged_target);

    let exchange = authority
        .prepare_transform_exchange_for_original(
            staged_target,
            transform_target,
            &original_identity,
            &original_tree,
            &staged_tree,
            scope.clone(),
        )
        .map_err(|error| format!("original identity changed before commit: {error}"));
    let exchange = exchange?;
    let staged_target = staged.persist()?;
    let receipt = match authority.execute_transform_exchange(exchange) {
        Ok(receipt) => receipt,
        Err(error) => {
            return Err(transform_exchange_error_with_cleanup(
                &authority,
                &staged_target,
                &staged_tree,
                &scope,
                format!("could not commit transform: {error}"),
            ));
        }
    };

    let committed_executable = if let Some(relative) = executable_relative.as_deref() {
        transform_target.join(relative)
    } else {
        transform_target.to_path_buf()
    };

    let committed = (|| {
        validate_native_output(&committed_executable)?;
        #[cfg(unix)]
        verify_transform_metadata(&committed_executable, approved_metadata)?;
        let committed_verify_args: Vec<&str> = if bundle.is_some() {
            vec!["--verify", "--deep", "--strict", transform_target_str]
        } else {
            vec!["--verify", "--strict", transform_target_str]
        };
        require_command_success(
            runner,
            CODESIGN_PATH,
            &committed_verify_args,
            CODESIGN_TIMEOUT,
            "committed signature verification",
        )
    })();
    if let Err(error) = committed {
        if let Err(restore) = authority.restore_transform_exchange(receipt) {
            tracing::error!(
                "transform verification failed and restoration failed; exact original rollback retained: {restore}"
            );
            return Err(format!(
                "{error}; restoration failed and the original was retained for recovery"
            ));
        }
        return Err(error);
    }

    authority
        .finalize_transform_exchange(receipt)
        .map_err(|error| format!("transform committed but rollback cleanup failed: {error}"))?;

    Ok(fresh.reclaimable)
}

fn transform_exchange_error_with_cleanup(
    authority: &crate::cleaner::MutationAuthority,
    staged_target: &Path,
    staged_tree: &crate::cleaner::TransformTreeIdentity,
    scope: &crate::cleaner::MutationScope,
    primary: String,
) -> String {
    match authority.discard_transform_stage_if_exact(staged_target, staged_tree, scope) {
        Ok(true) => primary,
        Ok(false) => format!(
            "{primary}; a bounded recovery artifact was retained because it may contain the original"
        ),
        Err(cleanup) => format!(
            "{primary}; persisted staging cleanup failed and the bounded artifact was retained: {cleanup}"
        ),
    }
}

/// The nearest `.app` bundle that contains `path`, if any.
fn enclosing_app_bundle(path: &Path) -> Option<PathBuf> {
    let app_ext = std::ffi::OsStr::new("app");
    path.ancestors()
        .find(|a| a.extension() == Some(app_ext))
        .map(Path::to_path_buf)
}

/// Whether the signature at `target` opts into the hardened runtime (or library
/// validation). Such code can't be ad-hoc re-signed without breaking launch, so
/// the thinner skips it. Probe failures and ambiguous output fail closed.
fn signature_allows_transform(runner: &dyn CommandRunner, target: &str) -> Result<bool, String> {
    let output = runner
        .run_with_timeout(
            CODESIGN_PATH,
            &["--display", "--verbose=2", target],
            CODESIGN_TIMEOUT,
        )
        .map_err(|error| format!("signature probe failed to run: {error}"))?;
    if !output.success {
        return Err(format!(
            "signature probe failed: {}",
            output.stderr_str().trim()
        ));
    }
    let text = format!("{}{}", output.stdout_str(), output.stderr_str()).to_lowercase();
    if !text.contains("codedirectory") || !text.contains("flags=") {
        return Err("signature probe returned ambiguous output".into());
    }
    Ok(!text.contains("(runtime)") && !text.contains("(library-validation)"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a minimal fat-header byte buffer (32-bit `fat_arch` entries) from
    /// `(cputype, cpusubtype, size)` triples. Only the header is needed — the
    /// scanner never reads slice payloads.
    fn fat_header(arches: &[(i32, i32, u32)]) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(&FAT_MAGIC.to_be_bytes());
        b.extend_from_slice(&(arches.len() as u32).to_be_bytes());
        for (cputype, cpusubtype, size) in arches {
            b.extend_from_slice(&cputype.to_be_bytes());
            b.extend_from_slice(&cpusubtype.to_be_bytes());
            b.extend_from_slice(&0u32.to_be_bytes()); // offset
            b.extend_from_slice(&size.to_be_bytes()); // size
            b.extend_from_slice(&0u32.to_be_bytes()); // align
        }
        b
    }

    #[test]
    fn parse_fat_slices_reads_universal_arm64_x86_64() {
        let bytes = fat_header(&[(CPU_TYPE_X86_64, 3, 1_000), (CPU_TYPE_ARM64, 0, 2_000)]);
        let slices = parse_fat_slices(&bytes).expect("valid fat");
        assert_eq!(slices.len(), 2);
        assert_eq!(slices[0].arch, "x86_64");
        assert_eq!(slices[0].size, 1_000);
        assert_eq!(slices[1].arch, "arm64");
        assert_eq!(slices[1].size, 2_000);
    }

    #[test]
    fn parse_fat_slices_names_variant_subtypes() {
        let bytes = fat_header(&[
            (CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64E, 1),
            (CPU_TYPE_X86_64, CPU_SUBTYPE_X86_64_H, 1),
        ]);
        let slices = parse_fat_slices(&bytes).unwrap();
        assert_eq!(slices[0].arch, "arm64e");
        assert_eq!(slices[1].arch, "x86_64h");
    }

    #[test]
    fn parse_fat_slices_rejects_thin_macho() {
        // MH_MAGIC_64 little-endian on disk: CF FA ED FE
        let bytes = [0xcf, 0xfa, 0xed, 0xfe, 0, 0, 0, 0];
        assert!(parse_fat_slices(&bytes).is_none());
    }

    #[test]
    fn parse_fat_slices_rejects_java_class_disguise() {
        // Java .class: 0xCAFEBABE then minor(0) major(52) => nfat_arch = 52 > cap.
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&FAT_MAGIC.to_be_bytes());
        bytes.extend_from_slice(&52u32.to_be_bytes());
        bytes.extend_from_slice(&[0u8; 64]);
        assert!(parse_fat_slices(&bytes).is_none());
    }

    #[test]
    fn parse_fat_slices_rejects_unknown_cputypes_only() {
        // nfat within cap but no recognized CPU type.
        let bytes = fat_header(&[(0x4242, 0, 1), (0x4243, 0, 1)]);
        assert!(parse_fat_slices(&bytes).is_none());
    }

    #[test]
    fn parse_fat_slices_rejects_truncated_header() {
        let bytes = [0xca, 0xfe, 0xba, 0xbe, 0, 0]; // missing nfat_arch tail
        assert!(parse_fat_slices(&bytes).is_none());
    }

    #[test]
    fn arch_name_maps_known_types() {
        assert_eq!(arch_name(CPU_TYPE_X86_64, 3), "x86_64");
        assert_eq!(arch_name(CPU_TYPE_ARM64, 0), "arm64");
        assert_eq!(arch_name(CPU_TYPE_X86, 3), "i386");
        assert_eq!(arch_name(0x99, 0), "cpu:0x00000099");
    }

    #[test]
    fn host_cputype_is_known_on_supported_arches() {
        // The test host is always arm64 or x86_64 in practice.
        let host = host_cputype();
        assert!(host == CPU_TYPE_ARM64 || host == CPU_TYPE_X86_64 || host == 0);
    }

    #[test]
    fn analyze_binary_skips_non_universal_file() {
        let tmp = tempfile::TempDir::new().unwrap();
        let f = tmp.path().join("thin");
        std::fs::write(&f, [0xcf, 0xfa, 0xed, 0xfe, 0, 0, 0, 0]).unwrap();
        assert!(analyze_binary("thin", &f).is_none());
    }

    #[test]
    fn analyze_binary_finds_removable_foreign_slice() {
        let host = host_cputype();
        if host == 0 {
            return; // unsupported host; nothing to assert
        }
        let foreign = if host == CPU_TYPE_ARM64 {
            CPU_TYPE_X86_64
        } else {
            CPU_TYPE_ARM64
        };
        let tmp = tempfile::TempDir::new().unwrap();
        let f = tmp.path().join("fat");
        std::fs::write(&f, fat_header(&[(host, 0, 4_096), (foreign, 0, 8_192)])).unwrap();

        let ub = analyze_binary("fat", &f).expect("universal with foreign slice");
        assert_eq!(ub.reclaimable, 8_192);
        assert_eq!(ub.removable_archs.len(), 1);
        assert_ne!(ub.removable_archs[0], arch_name(host, 0));
    }

    #[test]
    fn analyze_binary_skips_host_only_binary() {
        let host = host_cputype();
        if host == 0 {
            return;
        }
        let tmp = tempfile::TempDir::new().unwrap();
        let f = tmp.path().join("hostonly");
        // Single host slice -> nothing removable.
        std::fs::write(&f, fat_header(&[(host, 0, 4_096)])).unwrap();
        assert!(analyze_binary("hostonly", &f).is_none());
    }

    #[test]
    fn analyze_binary_skips_foreign_only_binary() {
        let host = host_cputype();
        if host == 0 {
            return;
        }
        let foreign = if host == CPU_TYPE_ARM64 {
            CPU_TYPE_X86_64
        } else {
            CPU_TYPE_ARM64
        };
        let tmp = tempfile::TempDir::new().unwrap();
        let f = tmp.path().join("foreignonly");
        // No host slice -> must NOT be thinned (would brick it).
        std::fs::write(&f, fat_header(&[(foreign, 0, 4_096)])).unwrap();
        assert!(analyze_binary("foreignonly", &f).is_none());
    }

    #[test]
    fn thin_dry_run_reports_without_mutating() {
        let host = host_cputype();
        if host == 0 {
            return;
        }
        let foreign = if host == CPU_TYPE_ARM64 {
            CPU_TYPE_X86_64
        } else {
            CPU_TYPE_ARM64
        };
        let tmp = tempfile::TempDir::new().unwrap();
        let f = tmp.path().join("fat");
        let bytes = fat_header(&[(host, 0, 4_096), (foreign, 0, 8_192)]);
        std::fs::write(&f, &bytes).unwrap();
        let ub = analyze_binary("fat", &f).unwrap();

        let scanner = UniversalBinaryScanner::new();
        let outcome = scanner.thin(std::slice::from_ref(&ub), true);
        assert_eq!(outcome.thinned, 1);
        assert_eq!(outcome.bytes_reclaimed, 8_192);
        assert!(outcome.errors.is_empty());
        // File is byte-for-byte unchanged.
        assert_eq!(std::fs::read(&f).unwrap(), bytes);
    }

    #[test]
    fn thin_one_refuses_protected_path() {
        let runner = SystemCommandRunner::new();
        let cleaner = crate::cleaner::Cleaner::new();
        // /bin/sh exists (so canonicalize succeeds) and /bin is protected.
        let err = thin_one(&runner, &cleaner, Path::new("/bin/sh"))
            .expect_err("protected path must be refused");
        assert!(err.contains("protected"));
    }

    #[test]
    fn thin_one_refuses_symlink_redirect_into_protected_path() {
        // A symlink whose target resolves into a protected location must be
        // refused — canonicalize() resolves it and is_protected() catches the
        // resolved path. This is the parent-symlink TOCTOU guard (bin-thin-4).
        let tmp = tempfile::TempDir::new().unwrap();
        let link = tmp.path().join("Sneaky");
        std::os::unix::fs::symlink("/usr/bin/true", &link).unwrap();

        let runner = SystemCommandRunner::new();
        let cleaner = crate::cleaner::Cleaner::new();
        let err = thin_one(&runner, &cleaner, &link)
            .expect_err("symlink resolving into /usr must be refused");
        assert!(err.contains("protected"), "got: {err}");
    }

    #[test]
    fn thin_one_skips_hardened_runtime_app() {
        use crate::utils::command_runner::mock::MockRunner;
        use crate::utils::CommandOutput;

        let host = host_cputype();
        if host == 0 {
            return;
        }
        let foreign = if host == CPU_TYPE_ARM64 {
            CPU_TYPE_X86_64
        } else {
            CPU_TYPE_ARM64
        };
        let tmp = tempfile::TempDir::new().unwrap();
        let macos = tmp.path().join("Foo.app/Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        let exec = macos.join("Foo");
        std::fs::write(&exec, fat_header(&[(host, 0, 4_096), (foreign, 0, 8_192)])).unwrap();

        let mock = MockRunner::new();
        // codesign --display reports the hardened-runtime flag.
        mock.expect(|prog, args| prog == CODESIGN_PATH && args.contains(&"--display"))
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(0),
                    success: true,
                    stdout: Vec::new(),
                    stderr: b"Executable=/x\nCodeDirectory v=20500 flags=0x10000(runtime)\n"
                        .to_vec(),
                })
            });
        // No lipo expectation: if thinning proceeded, the mock would panic.

        let cleaner = crate::cleaner::Cleaner::new();
        let err =
            thin_one(&mock, &cleaner, &exec).expect_err("hardened-runtime app must be skipped");
        assert!(err.contains("hardened runtime"), "got: {err}");
        mock.verify_all_consumed();
    }

    /// Build a `<root>/Foo.app/Contents/MacOS/Foo` fat binary and return the root.
    fn app_bundle_with_fat_binary(host: i32, foreign: i32) -> tempfile::TempDir {
        let tmp = tempfile::TempDir::new().unwrap();
        let macos = tmp.path().join("Foo.app/Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        std::fs::write(
            macos.join("Foo"),
            fat_header(&[(host, 0, 4_096), (foreign, 0, 8_192)]),
        )
        .unwrap();
        tmp
    }

    #[test]
    fn scan_marks_hardened_app_not_thinnable_and_excludes_from_total() {
        use crate::utils::command_runner::mock::MockRunner;
        use crate::utils::CommandOutput;

        let host = host_cputype();
        if host == 0 {
            return;
        }
        let foreign = if host == CPU_TYPE_ARM64 {
            CPU_TYPE_X86_64
        } else {
            CPU_TYPE_ARM64
        };
        let tmp = app_bundle_with_fat_binary(host, foreign);

        // codesign --display reports the hardened-runtime flag.
        let mock = MockRunner::new();
        mock.expect(|prog, args| prog == CODESIGN_PATH && args.contains(&"--display"))
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(0),
                    success: true,
                    stdout: Vec::new(),
                    stderr: b"CodeDirectory v=20500 flags=0x10000(runtime)\n".to_vec(),
                })
            });

        let scanner = UniversalBinaryScanner::with_runner(Arc::new(mock));
        let result = scanner.scan_paths(std::slice::from_ref(&tmp.path().to_path_buf()));

        assert_eq!(result.binaries.len(), 1, "the hardened app is still listed");
        assert!(
            !result.binaries[0].thinnable,
            "a hardened-runtime app must be marked non-thinnable"
        );
        assert_eq!(
            result.total_reclaimable, 0,
            "a non-thinnable app must not contribute to the reclaimable total"
        );
    }

    #[test]
    fn scan_marks_normal_app_thinnable_and_counts_it() {
        use crate::utils::command_runner::mock::MockRunner;
        use crate::utils::CommandOutput;

        let host = host_cputype();
        if host == 0 {
            return;
        }
        let foreign = if host == CPU_TYPE_ARM64 {
            CPU_TYPE_X86_64
        } else {
            CPU_TYPE_ARM64
        };
        let tmp = app_bundle_with_fat_binary(host, foreign);

        // codesign --display without a (runtime)/(library-validation) flag.
        let mock = MockRunner::new();
        mock.expect(|prog, args| prog == CODESIGN_PATH && args.contains(&"--display"))
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(0),
                    success: true,
                    stdout: Vec::new(),
                    stderr: b"CodeDirectory v=20500 flags=0x0(none)\n".to_vec(),
                })
            });

        let scanner = UniversalBinaryScanner::with_runner(Arc::new(mock));
        let result = scanner.scan_paths(std::slice::from_ref(&tmp.path().to_path_buf()));

        assert_eq!(result.binaries.len(), 1);
        assert!(
            result.binaries[0].thinnable,
            "a normal (non-hardened) app must be thinnable"
        );
        assert_eq!(
            result.total_reclaimable, 8_192,
            "the removable foreign slice size must be reclaimable"
        );
    }

    #[test]
    fn parse_fat_slices_reads_64bit_fat() {
        // FAT_MAGIC_64 with one arm64 fat_arch_64 entry (32 bytes).
        let mut b = Vec::new();
        b.extend_from_slice(&FAT_MAGIC_64.to_be_bytes());
        b.extend_from_slice(&1u32.to_be_bytes()); // nfat_arch
        b.extend_from_slice(&CPU_TYPE_ARM64.to_be_bytes()); // cputype
        b.extend_from_slice(&0i32.to_be_bytes()); // cpusubtype
        b.extend_from_slice(&0x4000u64.to_be_bytes()); // offset
        b.extend_from_slice(&0x2000u64.to_be_bytes()); // size
        b.extend_from_slice(&14u32.to_be_bytes()); // align
        b.extend_from_slice(&0u32.to_be_bytes()); // reserved

        let slices = parse_fat_slices(&b).expect("valid 64-bit fat");
        assert_eq!(slices.len(), 1);
        assert_eq!(slices[0].arch, "arm64");
        assert_eq!(slices[0].size, 0x2000);
    }

    #[test]
    fn analyze_binary_excludes_unknown_foreign_slice() {
        let host = host_cputype();
        if host == 0 {
            return;
        }
        // host slice + an UNKNOWN foreign cputype: the unknown slice is not a
        // valid lipo arch, so it must not appear in removable_archs (and with no
        // known removable slice, the binary is skipped entirely).
        let tmp = tempfile::TempDir::new().unwrap();
        let f = tmp.path().join("mixed");
        std::fs::write(&f, fat_header(&[(host, 0, 4_096), (0x4242, 0, 8_192)])).unwrap();
        assert!(analyze_binary("mixed", &f).is_none());
    }

    #[test]
    fn enclosing_app_bundle_finds_containing_app() {
        let p = Path::new("/Applications/Foo.app/Contents/MacOS/Foo");
        assert_eq!(
            enclosing_app_bundle(p),
            Some(PathBuf::from("/Applications/Foo.app"))
        );
        assert_eq!(enclosing_app_bundle(Path::new("/usr/local/bin/tool")), None);
    }

    #[test]
    fn native_slice_validation_rejects_invalid_and_foreign_only_output() {
        let host = host_cputype();
        if host == 0 {
            return;
        }
        let foreign = if host == CPU_TYPE_ARM64 {
            CPU_TYPE_X86_64
        } else {
            CPU_TYPE_ARM64
        };
        let temp = tempfile::TempDir::new().unwrap();
        let invalid = temp.path().join("invalid");
        let foreign_only = temp.path().join("foreign-only");
        std::fs::write(&invalid, b"not a Mach-O").unwrap();
        std::fs::write(&foreign_only, fat_header(&[(foreign, 0, 4_096)])).unwrap();

        assert!(validate_native_output(&invalid).is_err());
        assert!(validate_native_output(&foreign_only).is_err());
    }

    #[test]
    fn native_slice_validation_accepts_host_only_output() {
        let host = host_cputype();
        if host == 0 {
            return;
        }
        let temp = tempfile::TempDir::new().unwrap();
        let native = temp.path().join("native");
        std::fs::write(&native, fat_header(&[(host, 0, 4_096)])).unwrap();

        validate_native_output(&native).expect("host-only output must be committable");
    }

    #[cfg(unix)]
    #[test]
    fn transform_workspace_is_emerald_owned_and_mode_0700() {
        use std::os::unix::fs::PermissionsExt;

        let parent = tempfile::TempDir::new().unwrap();
        let workspace = create_transform_workspace(parent.path()).unwrap();
        let metadata = std::fs::metadata(workspace.path()).unwrap();

        assert_eq!(workspace.path().parent(), Some(parent.path()));
        assert_eq!(metadata.permissions().mode() & 0o777, 0o700);
        assert!(workspace
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(".emerald-thin-"));
    }

    fn success_output() -> crate::utils::CommandOutput {
        crate::utils::CommandOutput {
            status_code: Some(0),
            success: true,
            stdout: Vec::new(),
            stderr: Vec::new(),
        }
    }

    fn signature_probe_output() -> crate::utils::CommandOutput {
        crate::utils::CommandOutput {
            status_code: Some(0),
            success: true,
            stdout: Vec::new(),
            stderr: b"Executable=/fixture\nCodeDirectory v=20500 flags=0x0(none)\n".to_vec(),
        }
    }

    fn failed_output(message: &str) -> crate::utils::CommandOutput {
        crate::utils::CommandOutput {
            status_code: Some(1),
            success: false,
            stdout: Vec::new(),
            stderr: message.as_bytes().to_vec(),
        }
    }

    fn staged_fat_binary() -> (tempfile::TempDir, PathBuf, Vec<u8>, i32) {
        let host = host_cputype();
        assert_ne!(host, 0);
        let foreign = if host == CPU_TYPE_ARM64 {
            CPU_TYPE_X86_64
        } else {
            CPU_TYPE_ARM64
        };
        let temp = tempfile::TempDir::new().unwrap();
        let binary = temp.path().join("fat-binary");
        let original = fat_header(&[(host, 0, 4_096), (foreign, 0, 8_192)]);
        std::fs::write(&binary, &original).unwrap();
        (temp, binary, original, host)
    }

    fn assert_no_transform_workspace(parent: &Path) {
        let remains: Vec<_> = std::fs::read_dir(parent)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name())
            .filter(|name| {
                let name = name.to_string_lossy();
                name.starts_with(".emerald-thin-") || name.starts_with(".emerald-transform-")
            })
            .collect();
        assert!(
            remains.is_empty(),
            "owned transform artifacts remain: {remains:?}"
        );
    }

    #[test]
    fn staged_transform_artifacts_are_raii_until_persisted() {
        let parent = tempfile::tempdir().unwrap();
        let bundle = create_staged_bundle(parent.path()).unwrap();
        let bundle_path = bundle.path().to_path_buf();
        assert!(bundle_path.exists());
        drop(bundle);
        assert!(!bundle_path.exists());

        let binary = create_staged_binary(parent.path()).unwrap();
        let binary_path = binary.path().to_path_buf();
        assert!(binary_path.exists());
        drop(binary);
        assert!(!binary_path.exists());
        assert_no_transform_workspace(parent.path());
    }

    #[cfg(unix)]
    #[test]
    fn workspace_and_metadata_errors_drop_unpersisted_stage() {
        use std::os::unix::fs::PermissionsExt;

        fn fail_at_workspace(parent: &Path) -> Result<PathBuf, String> {
            let stage = create_staged_binary(parent)?;
            let path = stage.path().to_path_buf();
            create_transform_workspace(&parent.join("missing-parent"))?;
            Ok(path)
        }

        fn fail_at_metadata(parent: &Path) -> Result<PathBuf, String> {
            let stage = create_staged_binary(parent)?;
            let path = stage.path().to_path_buf();
            apply_transform_metadata(
                &parent.join("missing-output"),
                TransformMetadata {
                    mode: 0o700,
                    uid: 0,
                    gid: 0,
                },
            )?;
            Ok(path)
        }

        let parent = tempfile::tempdir().unwrap();
        assert!(fail_at_workspace(parent.path()).is_err());
        assert_no_transform_workspace(parent.path());
        assert!(fail_at_metadata(parent.path()).is_err());
        assert_no_transform_workspace(parent.path());

        let permission_stage = create_staged_binary(parent.path()).unwrap();
        let permission_path = permission_stage.path().to_path_buf();
        std::fs::set_permissions(&permission_path, std::fs::Permissions::from_mode(0o000)).unwrap();
        assert!(crate::cleaner::TransformTreeIdentity::capture(&permission_path).is_err());
        drop(permission_stage);
        assert!(!permission_path.exists());
    }

    #[test]
    fn persisted_cleanup_error_is_reported_and_retains_bounded_artifact() {
        let temp = tempfile::tempdir().unwrap();
        let scope_root = temp.path().join("scope");
        let displaced_root = temp.path().join("displaced-scope");
        let staged = scope_root.join(".emerald-transform-stage");
        std::fs::create_dir_all(&staged).unwrap();
        std::fs::write(staged.join("native"), b"native").unwrap();
        let staged_tree = crate::cleaner::TransformTreeIdentity::capture(&staged).unwrap();
        let scope = crate::cleaner::MutationScope::confined_to(&scope_root).unwrap();
        std::fs::rename(&scope_root, &displaced_root).unwrap();
        std::fs::create_dir_all(&scope_root).unwrap();

        let error = transform_exchange_error_with_cleanup(
            &crate::cleaner::MutationAuthority::new(),
            &staged,
            &staged_tree,
            &scope,
            "exchange failed".into(),
        );

        assert!(error.contains("cleanup failed"), "got: {error}");
        assert!(
            displaced_root
                .join(".emerald-transform-stage/native")
                .exists(),
            "cleanup failure must retain the bounded artifact"
        );
    }

    #[test]
    fn bundle_copy_error_cleans_raii_stage() {
        use crate::utils::command_runner::mock::MockRunner;

        let host = host_cputype();
        if host == 0 {
            return;
        }
        let foreign = if host == CPU_TYPE_ARM64 {
            CPU_TYPE_X86_64
        } else {
            CPU_TYPE_ARM64
        };
        let fixture = app_bundle_with_fat_binary(host, foreign);
        let binary = fixture.path().join("Foo.app/Contents/MacOS/Foo");
        let original = std::fs::read(&binary).unwrap();
        let mock = MockRunner::new();
        mock.expect(|program, args| program == CODESIGN_PATH && args.contains(&"--display"))
            .times(1)
            .returns(|_, _| Ok(signature_probe_output()));
        mock.expect(|program, _| program == DITTO_PATH)
            .times(1)
            .returns(|_, _| Ok(failed_output("copy failed")));

        let error = thin_one(&mock, &crate::cleaner::Cleaner::new(), &binary)
            .expect_err("bundle copy error must fail before persistence");

        assert!(error.contains("copy failed"), "got: {error}");
        assert_eq!(std::fs::read(&binary).unwrap(), original);
        assert_no_transform_workspace(fixture.path());
        mock.verify_all_consumed();
    }

    #[test]
    fn failure_before_commit_preserves_original_and_cleans_owned_workspace() {
        use crate::utils::command_runner::mock::MockRunner;

        let (temp, binary, original, _host) = staged_fat_binary();
        let mock = MockRunner::new();
        mock.expect(|program, args| program == CODESIGN_PATH && args.contains(&"--display"))
            .times(1)
            .returns(|_, _| Ok(signature_probe_output()));
        mock.expect(|program, _| program == LIPO_PATH)
            .times(1)
            .returns(|_, args| {
                std::fs::write(args.last().unwrap(), b"invalid output").unwrap();
                Ok(success_output())
            });

        let error = thin_one(&mock, &crate::cleaner::Cleaner::new(), &binary)
            .expect_err("invalid native output must fail before commit");

        assert!(error.contains("Mach-O"), "got: {error}");
        assert_eq!(std::fs::read(&binary).unwrap(), original);
        assert_no_transform_workspace(temp.path());
        mock.verify_all_consumed();
    }

    #[test]
    fn original_identity_mismatch_before_commit_preserves_external_replacement() {
        use crate::utils::command_runner::mock::MockRunner;

        let (temp, binary, _original, host) = staged_fat_binary();
        let external = b"external replacement must survive".to_vec();
        let mutated = binary.clone();
        let mock = MockRunner::new();
        mock.expect(|program, args| program == CODESIGN_PATH && args.contains(&"--display"))
            .times(1)
            .returns(|_, _| Ok(signature_probe_output()));
        mock.expect(|program, _| program == LIPO_PATH)
            .times(1)
            .returns(move |_, args| {
                std::fs::write(args.last().unwrap(), fat_header(&[(host, 0, 4_096)])).unwrap();
                std::fs::write(&mutated, &external).unwrap();
                Ok(success_output())
            });
        mock.expect(|program, args| program == CODESIGN_PATH && args.contains(&"--force"))
            .times(1)
            .returns(|_, _| Ok(success_output()));
        mock.expect(|program, args| program == CODESIGN_PATH && args.contains(&"--verify"))
            .times(1)
            .returns(|_, _| Ok(success_output()));

        let error = thin_one(&mock, &crate::cleaner::Cleaner::new(), &binary)
            .expect_err("stale source identity must block commit");

        assert!(
            error.contains("identity changed before commit"),
            "got: {error}"
        );
        assert_eq!(
            std::fs::read(&binary).unwrap(),
            b"external replacement must survive"
        );
        assert_no_transform_workspace(temp.path());
        mock.verify_all_consumed();
    }

    #[test]
    fn prepare_failure_occurs_while_staging_is_still_raii_owned() {
        use crate::utils::command_runner::mock::MockRunner;

        let (temp, binary, _original, host) = staged_fat_binary();
        let external = b"replacement before exchange preparation".to_vec();
        let mutated = binary.clone();
        let mock = MockRunner::new();
        mock.expect(|program, args| program == CODESIGN_PATH && args.contains(&"--display"))
            .times(1)
            .returns(|_, _| Ok(signature_probe_output()));
        mock.expect(|program, _| program == LIPO_PATH)
            .times(1)
            .returns(move |_, args| {
                std::fs::write(args.last().unwrap(), fat_header(&[(host, 0, 4_096)])).unwrap();
                Ok(success_output())
            });
        mock.expect(|program, args| program == CODESIGN_PATH && args.contains(&"--force"))
            .times(1)
            .returns(|_, _| Ok(success_output()));
        mock.expect(|program, args| program == CODESIGN_PATH && args.contains(&"--verify"))
            .times(1)
            .returns(|_, _| Ok(success_output()));

        let error =
            thin_one_with_preparation_hook(&mock, &crate::cleaner::Cleaner::new(), &binary, |_| {
                std::fs::write(&mutated, &external).unwrap()
            })
            .expect_err("prepare mismatch must fail before staging is persisted");

        assert!(
            error.contains("identity changed before commit"),
            "got: {error}"
        );
        assert_eq!(std::fs::read(&binary).unwrap(), external);
        assert_no_transform_workspace(temp.path());
        mock.verify_all_consumed();
    }

    #[test]
    fn transform_destination_conflict_is_rejected_without_overwrite() {
        let temp = tempfile::TempDir::new().unwrap();
        let source = temp.path().join("verified-output");
        let destination = temp.path().join("original");
        std::fs::write(&source, b"native").unwrap();
        std::fs::write(&destination, b"approved original").unwrap();
        let authority = crate::cleaner::MutationAuthority::new();
        let plan = authority
            .prepare_internal_state_replace(
                &source,
                &destination,
                crate::cleaner::MutationScope::confined_to(temp.path()).unwrap(),
            )
            .unwrap();
        std::fs::write(&destination, b"late destination conflict").unwrap();

        let error = authority
            .execute_move(plan)
            .expect_err("destination changed after approval");

        assert!(matches!(
            error,
            crate::cleaner::CleanError::DestinationConflict { .. }
        ));
        assert_eq!(
            std::fs::read(&destination).unwrap(),
            b"late destination conflict"
        );
        assert_eq!(std::fs::read(&source).unwrap(), b"native");
    }

    #[cfg(unix)]
    #[test]
    fn successful_transform_verifies_metadata_and_signature_then_removes_rollback() {
        use crate::utils::command_runner::mock::MockRunner;
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let (temp, binary, original, host) = staged_fat_binary();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o751)).unwrap();
        let parent = temp.path().to_path_buf();
        let expected_original = original.clone();
        let verify_count = Arc::new(AtomicUsize::new(0));
        let verify_count_in_mock = Arc::clone(&verify_count);
        let mock = MockRunner::new();
        mock.expect(|program, args| program == CODESIGN_PATH && args.contains(&"--display"))
            .times(1)
            .returns(|_, _| Ok(signature_probe_output()));
        mock.expect(|program, _| program == LIPO_PATH)
            .times(1)
            .returns(move |_, args| {
                std::fs::write(args.last().unwrap(), fat_header(&[(host, 0, 4_096)])).unwrap();
                Ok(success_output())
            });
        mock.expect(|program, args| program == CODESIGN_PATH && args.contains(&"--force"))
            .times(1)
            .returns(|_, _| Ok(success_output()));
        mock.expect(|program, args| program == CODESIGN_PATH && args.contains(&"--verify"))
            .times(2)
            .returns(move |_, _| {
                let call = verify_count_in_mock.fetch_add(1, Ordering::SeqCst);
                if call == 1 {
                    let rollback_is_exact_original = std::fs::read_dir(&parent)
                        .unwrap()
                        .flatten()
                        .filter(|entry| {
                            entry
                                .file_name()
                                .to_string_lossy()
                                .starts_with(".emerald-transform-")
                        })
                        .any(|entry| std::fs::read(entry.path()).ok() == Some(expected_original.clone()));
                    assert!(
                        rollback_is_exact_original,
                        "exact original must remain as sibling rollback until committed verification passes"
                    );
                }
                Ok(success_output())
            });

        let reclaimed = thin_one(&mock, &crate::cleaner::Cleaner::new(), &binary).unwrap();

        assert_eq!(reclaimed, 8_192);
        assert_ne!(std::fs::read(&binary).unwrap(), original);
        validate_native_output(&binary).unwrap();
        assert_eq!(
            std::fs::metadata(&binary).unwrap().permissions().mode() & 0o777,
            0o751
        );
        assert_eq!(verify_count.load(Ordering::SeqCst), 2);
        assert_no_transform_workspace(temp.path());
        mock.verify_all_consumed();
    }

    #[test]
    fn failed_committed_signature_verification_restores_original() {
        use crate::utils::command_runner::mock::MockRunner;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let (temp, binary, original, host) = staged_fat_binary();
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_in_mock = Arc::clone(&calls);
        let mock = MockRunner::new();
        mock.expect(|program, args| program == CODESIGN_PATH && args.contains(&"--display"))
            .times(1)
            .returns(|_, _| Ok(signature_probe_output()));
        mock.expect(|program, _| program == LIPO_PATH)
            .times(1)
            .returns(move |_, args| {
                std::fs::write(args.last().unwrap(), fat_header(&[(host, 0, 4_096)])).unwrap();
                Ok(success_output())
            });
        mock.expect(|program, args| program == CODESIGN_PATH && args.contains(&"--force"))
            .times(1)
            .returns(|_, _| Ok(success_output()));
        mock.expect(|program, args| program == CODESIGN_PATH && args.contains(&"--verify"))
            .times(2)
            .returns(move |_, _| {
                if calls_in_mock.fetch_add(1, Ordering::SeqCst) == 0 {
                    Ok(success_output())
                } else {
                    Ok(failed_output("signature mismatch"))
                }
            });

        let error = thin_one(&mock, &crate::cleaner::Cleaner::new(), &binary)
            .expect_err("unverified commit must roll back");

        assert!(error.contains("signature mismatch"), "got: {error}");
        assert_eq!(std::fs::read(&binary).unwrap(), original);
        assert_no_transform_workspace(temp.path());
        mock.verify_all_consumed();
    }

    #[test]
    fn signature_probe_failure_or_ambiguous_output_marks_app_non_thinnable() {
        use crate::utils::command_runner::mock::MockRunner;

        let host = host_cputype();
        if host == 0 {
            return;
        }
        let foreign = if host == CPU_TYPE_ARM64 {
            CPU_TYPE_X86_64
        } else {
            CPU_TYPE_ARM64
        };
        let fixture = app_bundle_with_fat_binary(host, foreign);
        let mock = MockRunner::new();
        mock.expect(|program, args| program == "/usr/bin/codesign" && args.contains(&"--display"))
            .times(1)
            .returns(|_, _| Ok(success_output()));

        let result = UniversalBinaryScanner::with_runner(Arc::new(mock))
            .scan_paths(&[fixture.path().to_path_buf()]);

        assert_eq!(result.binaries.len(), 1);
        assert!(!result.binaries[0].thinnable);
        assert_eq!(result.total_reclaimable, 0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn real_signed_app_is_staged_signed_verified_and_exchanged_as_whole_bundle() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        use std::process::Command;

        let temp = tempfile::tempdir().unwrap();
        let app = temp.path().join("Fixture.app");
        let macos = app.join("Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        let executable = macos.join("Fixture");
        std::fs::copy("/usr/bin/true", &executable).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(
            app.join("Contents/Info.plist"),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>com.emerald.fixture</string>
<key>CFBundleExecutable</key><string>Fixture</string>
<key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>"#,
        )
        .unwrap();
        let signed = Command::new("/usr/bin/codesign")
            .args(["--force", "--deep", "--sign", "-", app.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(
            signed.status.success(),
            "{}",
            String::from_utf8_lossy(&signed.stderr)
        );
        let original_bundle_inode = std::fs::metadata(&app).unwrap().ino();

        let reclaimed = thin_one(
            &SystemCommandRunner::new(),
            &crate::cleaner::Cleaner::new(),
            &executable,
        )
        .expect("real ad-hoc signed app transaction must succeed");

        assert!(reclaimed > 0);
        assert_ne!(
            std::fs::metadata(&app).unwrap().ino(),
            original_bundle_inode,
            "the whole staged bundle, not only its executable, must be exchanged"
        );
        validate_native_output(&app.join("Contents/MacOS/Fixture")).unwrap();
        let verified = Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict", app.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(
            verified.status.success(),
            "{}",
            String::from_utf8_lossy(&verified.stderr)
        );
        assert_no_transform_workspace(temp.path());
    }
}
