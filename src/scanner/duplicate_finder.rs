//! Duplicate file finder using SHA-256 hashing
//!
//! Finds duplicate files by comparing file hashes.
//! Uses a three-stage approach for efficiency:
//! 1. Group files by size
//! 2. Cheap-fingerprint files with matching sizes
//! 3. Fully hash only fingerprint matches

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
#[cfg(test)]
use std::sync::Arc;
use std::time::Instant;

use crate::scanner::consent_guarded::{GuardedEntry, GuardedWalk};
use anyhow::Result;
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use tracing::{debug, info};

use crate::cleaner::FileIdentity;

/// Size threshold above which quick hashing samples first+mid+last 64KB.
/// Smaller files are cheap-fingerprinted in full before selective full hashing.
const QUICK_HASH_THRESHOLD: u64 = 10 * 1024 * 1024; // 10 MB

/// Chunk size for quick hash sampling (64 KB per region).
/// Three regions (first + mid + last) = 192 KB max I/O per file,
/// which is negligible compared to full-hashing multi-GB files.
const QUICK_HASH_CHUNK_SIZE: u64 = 64 * 1024; // 64 KB

#[derive(Debug, thiserror::Error)]
pub enum DuplicateScanError {
    #[error("duplicate scan cancelled")]
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DuplicateReadError {
    Cancelled,
    Invalidated,
    Io,
}

#[derive(Debug, Clone)]
pub(crate) struct DuplicateCandidate {
    pub(crate) path: PathBuf,
    pub(crate) identity: FileIdentity,
    pub(crate) verified_digest: Option<[u8; 32]>,
    canonical_root: PathBuf,
    root_identity: FileIdentity,
    #[cfg(not(target_os = "macos"))]
    allocated_bytes: u64,
}

impl DuplicateCandidate {
    #[cfg(test)]
    fn capture(path: PathBuf) -> std::result::Result<Self, DuplicateReadError> {
        let root = path
            .parent()
            .ok_or(DuplicateReadError::Invalidated)?
            .to_path_buf();
        Self::capture_in_root(path, &root)
    }

    fn capture_in_root(
        path: PathBuf,
        root: &Path,
    ) -> std::result::Result<Self, DuplicateReadError> {
        let lexical_root = std::fs::symlink_metadata(root).map_err(|_| DuplicateReadError::Io)?;
        if lexical_root.file_type().is_symlink() || !lexical_root.is_dir() {
            return Err(DuplicateReadError::Invalidated);
        }
        let canonical_root = std::fs::canonicalize(root).map_err(|_| DuplicateReadError::Io)?;
        let canonical_path = std::fs::canonicalize(&path).map_err(|_| DuplicateReadError::Io)?;
        if !canonical_path.starts_with(&canonical_root) {
            return Err(DuplicateReadError::Invalidated);
        }
        let root_identity =
            FileIdentity::capture(&canonical_root).map_err(|_| DuplicateReadError::Io)?;
        let metadata = std::fs::symlink_metadata(&path).map_err(|_| DuplicateReadError::Io)?;
        let identity = FileIdentity::from_metadata(&metadata);
        if !identity.is_file() {
            return Err(DuplicateReadError::Invalidated);
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        let allocated_bytes = {
            use std::os::unix::fs::MetadataExt;
            metadata.blocks().saturating_mul(512)
        };
        #[cfg(all(not(unix), not(target_os = "macos")))]
        let allocated_bytes = metadata.len();
        Ok(Self {
            path,
            identity,
            verified_digest: None,
            canonical_root,
            root_identity,
            #[cfg(not(target_os = "macos"))]
            allocated_bytes,
        })
    }
}

#[derive(Debug, Clone)]
pub struct DuplicateGroup {
    pub paths: Vec<PathBuf>,
    pub keeper_path: PathBuf,
    pub(crate) candidates: Vec<DuplicateCandidate>,
    pub(crate) keeper_index: usize,
    pub file_size: u64,
    pub logical_wasted_bytes: u64,
    /// Conservative capacity estimate. `None` means the filesystem may share
    /// extents (for example APFS clones), so no capacity claim is made.
    pub reclaimable_capacity: Option<u64>,
}

#[derive(Debug, Clone, Default)]
pub struct DuplicateScanMetrics {
    pub elapsed_ms: u64,
    pub files_seen: u64,
    pub cheap_fingerprints: u64,
    pub full_hashes: u64,
    pub cancellation_checks: u64,
    pub rss_start_bytes: Option<u64>,
    pub rss_end_bytes: Option<u64>,
    pub max_observed_open_fds: Option<u64>,
    /// Folders the walk could not open and files that could not be read to the end.
    pub files_unreadable: u64,
}

#[derive(Debug, Clone)]
pub struct DuplicateScanReport {
    pub groups: Vec<DuplicateGroup>,
    pub metrics: DuplicateScanMetrics,
}

#[derive(Default)]
struct ScanCounters {
    files_seen: AtomicU64,
    cheap_fingerprints: AtomicU64,
    full_hashes: AtomicU64,
    cancellation_checks: AtomicU64,
    max_observed_open_fds: AtomicU64,
    unreadable: AtomicU64,
}

// ─── Bloom filter for memory-efficient size pre-filtering ──────────

/// Compact bloom filter for u64 values.
///
/// Used during duplicate detection to identify file sizes that appear
/// more than once *without* storing a PathBuf per file. At 1% FPR and
/// 10M items the filter uses ~12 MB vs ~200+ MB for a full HashMap.
/// False positives only cause a harmless extra hash pass.
struct BloomFilter {
    bits: Vec<u64>,
    num_hashes: u32,
    mask: u64,
}

impl BloomFilter {
    /// Create a bloom filter sized for `expected_items` with the given FPR.
    fn new(expected_items: usize, fpr: f64) -> Self {
        let num_bits =
            (-(expected_items as f64) * fpr.ln() / (2.0f64.ln().powi(2))).ceil() as usize;
        let num_bits = num_bits.next_power_of_two().max(64);
        let num_hashes = ((num_bits as f64 / expected_items as f64) * 2.0f64.ln()).ceil() as u32;
        Self {
            bits: vec![0u64; num_bits / 64],
            num_hashes: num_hashes.max(1),
            mask: (num_bits - 1) as u64,
        }
    }

    fn insert(&mut self, value: u64) {
        for i in 0..self.num_hashes {
            let idx = self.probe(value, i);
            self.bits[idx / 64] |= 1u64 << (idx % 64);
        }
    }

    fn contains(&self, value: u64) -> bool {
        (0..self.num_hashes).all(|i| {
            let idx = self.probe(value, i);
            self.bits[idx / 64] & (1u64 << (idx % 64)) != 0
        })
    }

    /// Double-hashing probe: h(i) = h1 + i·h2.
    fn probe(&self, value: u64, i: u32) -> usize {
        let h1 = value.wrapping_mul(0x517c_c1b7_2722_0a95);
        let h2 = value
            .wrapping_mul(0x6c62_272e_07bb_0142)
            .wrapping_add(0x9e37_79b9_7f4a_7c15);
        (h1.wrapping_add((i as u64).wrapping_mul(h2)) & self.mask) as usize
    }
}

// ─── Duplicate finder ──────────────────────────────────────────────

/// Duplicate file finder
pub struct DuplicateFinder {
    /// Buffer size for reading files (64KB)
    buffer_size: usize,
    /// Offer only the files Large Files would: no hidden items, bundle
    /// contents, managed libraries, model stores or project output.
    personal_scope: bool,
    exclusions: crate::cleaner::user_exclusions::PathExclusionSet,
    #[cfg(test)]
    hash_chunk_observer: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    #[cfg(test)]
    open_fd_sample_observer: Option<Arc<dyn Fn(u64) + Send + Sync>>,
}

impl DuplicateFinder {
    /// Create a new DuplicateFinder without a cache.
    pub fn new() -> Self {
        Self {
            buffer_size: crate::DEFAULT_IO_BUFFER_SIZE,
            personal_scope: false,
            exclusions: Default::default(),
            #[cfg(test)]
            hash_chunk_observer: None,
            #[cfg(test)]
            open_fd_sample_observer: None,
        }
    }

    /// Same scope as Large Files, minus the user's exclusions.
    pub(crate) fn personal_files_excluding(
        mut self,
        exclusions: crate::cleaner::user_exclusions::PathExclusionSet,
    ) -> Self {
        self.personal_scope = true;
        self.exclusions = exclusions;
        self
    }

    fn walks(&self, entry: &GuardedEntry) -> bool {
        entry.depth() == 0
            || !(self.exclusions.covers(entry.path())
                || self.personal_scope
                    && crate::scanner::large_files::outside_personal_scope(
                        entry.path(),
                        entry.file_type().is_dir(),
                    ))
    }

    /// Create a DuplicateFinder with an incremental hash cache.
    ///
    /// The legacy path/size/mtime cache cannot prove object identity, so the
    /// object-bound duplicate scanner intentionally treats this constructor
    /// as an uncached scanner until the cache schema is identity-bound.
    pub fn with_cache() -> Self {
        Self::new()
    }

    #[cfg(test)]
    fn with_hash_chunk_observer(
        mut self,
        observer: impl Fn(usize) + Send + Sync + 'static,
    ) -> Self {
        self.hash_chunk_observer = Some(Arc::new(observer));
        self
    }

    #[cfg(test)]
    fn with_open_fd_sample_observer(
        mut self,
        observer: impl Fn(u64) + Send + Sync + 'static,
    ) -> Self {
        self.open_fd_sample_observer = Some(Arc::new(observer));
        self
    }

    /// Find duplicate files in the given paths
    ///
    /// Returns groups of duplicate files (each group contains paths to identical files)
    pub fn find_duplicates(&self, paths: &[PathBuf], min_size: u64) -> Result<Vec<Vec<PathBuf>>> {
        let report = self
            .find_duplicates_controlled(paths, min_size, &AtomicBool::new(false))
            .map_err(anyhow::Error::from)?;
        Ok(report.groups.into_iter().map(|group| group.paths).collect())
    }

    pub fn find_duplicates_controlled(
        &self,
        paths: &[PathBuf],
        min_size: u64,
        cancelled: &AtomicBool,
    ) -> std::result::Result<DuplicateScanReport, DuplicateScanError> {
        info!("Starting duplicate scan, min_size: {} bytes", min_size);
        let started = Instant::now();
        let rss_start_bytes = current_rss_bytes();
        let counters = ScanCounters::default();
        observe_open_fds(&counters);
        check_cancelled(cancelled, &counters)?;

        // Phase 1: Group files by size
        let files_by_size = self.group_by_size_controlled(paths, min_size, cancelled, &counters)?;
        let potential_duplicates: Vec<_> = files_by_size
            .into_iter()
            .filter(|(_, files)| files.len() > 1)
            .collect();

        info!(
            "Found {} size groups with potential duplicates",
            potential_duplicates.len()
        );

        // Phase 2: Hash files with same size and group by hash
        let grouped: std::result::Result<Vec<Vec<Vec<DuplicateCandidate>>>, DuplicateScanError> =
            potential_duplicates
                .par_iter()
                .map(|(_, files)| {
                    self.find_duplicates_in_group_controlled(files, cancelled, &counters)
                })
                .collect();
        let duplicates: Vec<Vec<DuplicateCandidate>> = grouped?.into_iter().flatten().collect();

        let total_groups = duplicates.len();
        let total_duplicates: usize = duplicates.iter().map(|g| g.len() - 1).sum();

        info!(
            "Found {} duplicate groups with {} total duplicate files",
            total_groups, total_duplicates
        );

        let groups = duplicates
            .into_iter()
            .filter_map(build_duplicate_group)
            .collect();
        observe_open_fds(&counters);
        Ok(DuplicateScanReport {
            groups,
            metrics: DuplicateScanMetrics {
                elapsed_ms: started.elapsed().as_millis() as u64,
                files_seen: counters.files_seen.load(Ordering::Relaxed),
                cheap_fingerprints: counters.cheap_fingerprints.load(Ordering::Relaxed),
                full_hashes: counters.full_hashes.load(Ordering::Relaxed),
                cancellation_checks: counters.cancellation_checks.load(Ordering::Relaxed),
                files_unreadable: counters.unreadable.load(Ordering::Relaxed),
                rss_start_bytes,
                rss_end_bytes: current_rss_bytes(),
                max_observed_open_fds: match counters.max_observed_open_fds.load(Ordering::Relaxed)
                {
                    0 => None,
                    count => Some(count),
                },
            },
        })
    }

    /// Group files by their size using a two-pass bloom-filter strategy.
    ///
    /// **Pass 1** — walk every file, recording only the `u64` size into a
    /// bloom filter (~12 MB for 10M files at 1% FPR). Sizes seen more than
    /// once are promoted to a compact `HashSet<u64>`.
    ///
    /// **Pass 2** — walk again, collecting `PathBuf`s only for files whose
    /// size is in the candidate set. This avoids allocating millions of
    /// PathBufs for unique-sized files that can never be duplicates.
    #[cfg(test)]
    fn group_by_size(&self, paths: &[PathBuf], min_size: u64) -> HashMap<u64, Vec<PathBuf>> {
        self.group_by_size_controlled(
            paths,
            min_size,
            &AtomicBool::new(false),
            &ScanCounters::default(),
        )
        .unwrap_or_default()
        .into_iter()
        .map(|(size, candidates)| {
            (
                size,
                candidates
                    .into_iter()
                    .map(|candidate| candidate.path)
                    .collect(),
            )
        })
        .collect()
    }

    fn group_by_size_controlled(
        &self,
        paths: &[PathBuf],
        min_size: u64,
        cancelled: &AtomicBool,
        counters: &ScanCounters,
    ) -> std::result::Result<HashMap<u64, Vec<DuplicateCandidate>>, DuplicateScanError> {
        // Pass 1: identify sizes that appear more than once.
        let mut bloom = BloomFilter::new(1_000_000, 0.01);
        let mut candidate_sizes: HashSet<u64> = HashSet::new();

        for path in paths {
            if self.exclusions.covers(path) {
                continue;
            }
            for entry in GuardedWalk::new(path)
                .filter_entry(|entry| self.walks(entry))
                // Counted once here; the second pass walks the same tree.
                .filter_map(|e| {
                    e.map_err(|_| counters.unreadable.fetch_add(1, Ordering::Relaxed))
                        .ok()
                })
            {
                observe_open_fds(counters);
                check_cancelled(cancelled, counters)?;
                if !entry.file_type().is_file() {
                    continue;
                }
                if let Ok(metadata) = std::fs::symlink_metadata(entry.path()) {
                    if !metadata.is_file() {
                        continue;
                    }
                    counters.files_seen.fetch_add(1, Ordering::Relaxed);
                    let size = metadata.len();
                    if size >= min_size {
                        if bloom.contains(size) {
                            candidate_sizes.insert(size);
                        } else {
                            bloom.insert(size);
                        }
                    }
                }
            }
        }

        if candidate_sizes.is_empty() {
            return Ok(HashMap::new());
        }

        debug!(
            "Bloom pass: {} candidate sizes from filesystem walk",
            candidate_sizes.len()
        );

        // Pass 2: collect paths only for candidate sizes.
        let mut size_groups: HashMap<u64, Vec<DuplicateCandidate>> =
            HashMap::with_capacity(candidate_sizes.len());
        #[cfg(unix)]
        let mut seen_objects = HashSet::new();

        for path in paths {
            if self.exclusions.covers(path) {
                continue;
            }
            for entry in GuardedWalk::new(path)
                .filter_entry(|entry| self.walks(entry))
                .filter_map(|e| e.ok())
            {
                observe_open_fds(counters);
                check_cancelled(cancelled, counters)?;
                if !entry.file_type().is_file() {
                    continue;
                }
                if let Ok(candidate) =
                    DuplicateCandidate::capture_in_root(entry.path().to_path_buf(), path)
                {
                    let metadata_size = candidate.identity.logical_size();
                    let size = metadata_size;
                    if size >= min_size && candidate_sizes.contains(&size) {
                        #[cfg(unix)]
                        {
                            if !seen_objects.insert(candidate.identity.object_key()) {
                                continue;
                            }
                        }
                        size_groups.entry(size).or_default().push(candidate);
                    }
                }
            }
        }

        Ok(size_groups)
    }

    /// Find duplicates within a group of same-sized files
    fn find_duplicates_in_group_controlled(
        &self,
        files: &[DuplicateCandidate],
        cancelled: &AtomicBool,
        counters: &ScanCounters,
    ) -> std::result::Result<Vec<Vec<DuplicateCandidate>>, DuplicateScanError> {
        if files.len() < 2 {
            return Ok(Vec::new());
        }

        // Phase 2: every equal-size candidate receives a cheap fingerprint.
        let mut quick_groups: HashMap<String, Vec<DuplicateCandidate>> = HashMap::new();
        for file in files {
            check_cancelled(cancelled, counters)?;
            match self.compute_quick_hash_controlled(file, cancelled, counters) {
                Ok(hash) => {
                    counters.cheap_fingerprints.fetch_add(1, Ordering::Relaxed);
                    quick_groups.entry(hash).or_default().push(file.clone());
                }
                Err(DuplicateReadError::Cancelled) => return Err(DuplicateScanError::Cancelled),
                Err(_) => {
                    counters.unreadable.fetch_add(1, Ordering::Relaxed);
                    debug!("Failed to fingerprint a duplicate candidate; detail redacted");
                }
            }
        }

        // Phase 3: full SHA-256 only within cheap-fingerprint matches.
        let mut result = Vec::new();
        for (_, candidates) in quick_groups
            .into_iter()
            .filter(|(_, group)| group.len() > 1)
        {
            let mut hash_groups: HashMap<[u8; 32], Vec<DuplicateCandidate>> = HashMap::new();
            for file in &candidates {
                check_cancelled(cancelled, counters)?;
                match self.compute_hash_cached(file, cancelled, counters) {
                    Ok(hash) => {
                        counters.full_hashes.fetch_add(1, Ordering::Relaxed);
                        let mut verified = file.clone();
                        verified.verified_digest = Some(hash);
                        hash_groups.entry(hash).or_default().push(verified);
                    }
                    Err(DuplicateReadError::Cancelled) => {
                        return Err(DuplicateScanError::Cancelled)
                    }
                    Err(_) => {
                        counters.unreadable.fetch_add(1, Ordering::Relaxed);
                        debug!("Failed to fully hash a duplicate candidate; detail redacted");
                    }
                }
            }
            result.extend(hash_groups.into_values().filter(|group| group.len() > 1));
        }
        Ok(result)
    }

    /// Compute SHA-256 hash, consulting the cache first if available.
    ///
    /// Cache hit = skip I/O entirely. Cache miss = compute + store.
    fn compute_hash_cached(
        &self,
        candidate: &DuplicateCandidate,
        cancelled: &AtomicBool,
        counters: &ScanCounters,
    ) -> std::result::Result<[u8; 32], DuplicateReadError> {
        // The legacy path/size/mtime cache does not bind inode identity. A
        // duplicate mutation capability must derive from bytes read from the
        // exact descriptor captured by this scan, so controlled scans always
        // perform the full descriptor hash.
        self.compute_hash_controlled(candidate, cancelled, counters)
    }

    /// Compute SHA-256 hash of a file.
    ///
    /// Large files use 2 MiB descriptor-backed read chunks. Smaller files use
    /// the default I/O buffer. Both paths check cancellation between chunks.
    fn compute_hash_controlled(
        &self,
        candidate: &DuplicateCandidate,
        cancelled: &AtomicBool,
        counters: &ScanCounters,
    ) -> std::result::Result<[u8; 32], DuplicateReadError> {
        let file = self.open_verified_candidate_observed(candidate, counters)?;
        let metadata = file.metadata().map_err(|_| DuplicateReadError::Io)?;
        let file_size = metadata.len();
        let buffer_size = if file_size >= QUICK_HASH_THRESHOLD {
            2 * 1024 * 1024
        } else {
            self.buffer_size
        };
        let mut reader = BufReader::with_capacity(buffer_size, file);
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; buffer_size];
        #[cfg(test)]
        let mut chunk_index = 0;

        loop {
            #[cfg(test)]
            if let Some(observer) = &self.hash_chunk_observer {
                observer(chunk_index);
            }
            check_read_cancelled(cancelled, counters)?;
            let bytes_read = reader
                .read(&mut buffer)
                .map_err(|_| DuplicateReadError::Io)?;
            if bytes_read == 0 {
                break;
            }
            hasher.update(&buffer[..bytes_read]);
            #[cfg(test)]
            {
                chunk_index += 1;
            }
        }
        let after = reader
            .get_ref()
            .metadata()
            .map_err(|_| DuplicateReadError::Io)?;
        if FileIdentity::from_metadata(&after) != candidate.identity {
            return Err(DuplicateReadError::Invalidated);
        }
        Ok(hasher.finalize().into())
    }

    #[cfg(test)]
    fn compute_hash(&self, path: &Path) -> Result<String> {
        let candidate = DuplicateCandidate::capture(path.to_path_buf())
            .map_err(|_| anyhow::anyhow!("candidate unavailable"))?;
        self.compute_hash_controlled(
            &candidate,
            &AtomicBool::new(false),
            &ScanCounters::default(),
        )
        .map(hex::encode)
        .map_err(|_| anyhow::anyhow!("candidate hash failed"))
    }

    /// Quick hash using three regions: first, middle, and last 64 KB chunks.
    ///
    /// Sampling three spread-out regions catches differences that a
    /// first+last-only approach would miss (e.g. ISO images, VM disks,
    /// video files where headers and trailers are identical but content
    /// diverges in the middle). Total I/O ≤ 192 KB per file.
    fn compute_quick_hash_controlled(
        &self,
        candidate: &DuplicateCandidate,
        cancelled: &AtomicBool,
        counters: &ScanCounters,
    ) -> std::result::Result<String, DuplicateReadError> {
        use std::io::{Seek, SeekFrom};

        let mut file = self.open_verified_candidate_observed(candidate, counters)?;
        let metadata = file.metadata().map_err(|_| DuplicateReadError::Io)?;
        let file_size = metadata.len();

        let mut hasher = Sha256::new();
        let chunk = QUICK_HASH_CHUNK_SIZE;
        let mut buffer = vec![0u8; chunk as usize];

        // Region 1: first chunk
        check_read_cancelled(cancelled, counters)?;
        let bytes_read = file.read(&mut buffer).map_err(|_| DuplicateReadError::Io)?;
        hasher.update(&buffer[..bytes_read]);

        // Region 2: middle chunk (centered at file_size / 2)
        if file_size > chunk * 3 {
            let mid_offset = (file_size / 2).saturating_sub(chunk / 2);
            check_read_cancelled(cancelled, counters)?;
            file.seek(SeekFrom::Start(mid_offset))
                .map_err(|_| DuplicateReadError::Io)?;
            let bytes_read = file.read(&mut buffer).map_err(|_| DuplicateReadError::Io)?;
            hasher.update(&buffer[..bytes_read]);
        }

        // Region 3: last chunk
        if file_size > chunk * 2 {
            let tail_offset = file_size.saturating_sub(chunk);
            check_read_cancelled(cancelled, counters)?;
            file.seek(SeekFrom::Start(tail_offset))
                .map_err(|_| DuplicateReadError::Io)?;
            let bytes_read = file.read(&mut buffer).map_err(|_| DuplicateReadError::Io)?;
            hasher.update(&buffer[..bytes_read]);
        }

        // Include file size in hash for extra differentiation
        hasher.update(file_size.to_le_bytes());

        let after = file.metadata().map_err(|_| DuplicateReadError::Io)?;
        if FileIdentity::from_metadata(&after) != candidate.identity {
            return Err(DuplicateReadError::Invalidated);
        }
        Ok(hex::encode(hasher.finalize()))
    }

    fn open_verified_candidate_observed(
        &self,
        candidate: &DuplicateCandidate,
        counters: &ScanCounters,
    ) -> std::result::Result<File, DuplicateReadError> {
        let file = open_verified_candidate(candidate, counters)?;
        #[cfg(test)]
        if let Some(observer) = &self.open_fd_sample_observer {
            observer(counters.max_observed_open_fds.load(Ordering::Relaxed));
        }
        Ok(file)
    }

    #[cfg(test)]
    fn compute_quick_hash(&self, path: &Path) -> Result<String> {
        let candidate = DuplicateCandidate::capture(path.to_path_buf())
            .map_err(|_| anyhow::anyhow!("candidate unavailable"))?;
        self.compute_quick_hash_controlled(
            &candidate,
            &AtomicBool::new(false),
            &ScanCounters::default(),
        )
        .map_err(|_| anyhow::anyhow!("candidate fingerprint failed"))
    }
}

fn open_verified_candidate(
    candidate: &DuplicateCandidate,
    counters: &ScanCounters,
) -> std::result::Result<File, DuplicateReadError> {
    let current_root = FileIdentity::capture(&candidate.canonical_root)
        .map_err(|_| DuplicateReadError::Invalidated)?;
    if !candidate.root_identity.matches_scope_root(&current_root) {
        return Err(DuplicateReadError::Invalidated);
    }
    let canonical_path =
        std::fs::canonicalize(&candidate.path).map_err(|_| DuplicateReadError::Invalidated)?;
    if !canonical_path.starts_with(&candidate.canonical_root) {
        return Err(DuplicateReadError::Invalidated);
    }
    #[cfg(unix)]
    let file = {
        use std::ffi::CString;
        use std::os::fd::FromRawFd;
        use std::os::unix::ffi::OsStrExt;
        let path = CString::new(candidate.path.as_os_str().as_bytes())
            .map_err(|_| DuplicateReadError::Invalidated)?;
        let fd = unsafe {
            libc::open(
                path.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::ELOOP) => DuplicateReadError::Invalidated,
                _ => DuplicateReadError::Io,
            });
        }
        unsafe { File::from_raw_fd(fd) }
    };
    #[cfg(not(unix))]
    let file = File::open(&candidate.path).map_err(|_| DuplicateReadError::Io)?;

    observe_open_fds(counters);
    let metadata = file.metadata().map_err(|_| DuplicateReadError::Io)?;
    if FileIdentity::from_metadata(&metadata) != candidate.identity {
        return Err(DuplicateReadError::Invalidated);
    }
    Ok(file)
}

fn check_read_cancelled(
    cancelled: &AtomicBool,
    counters: &ScanCounters,
) -> std::result::Result<(), DuplicateReadError> {
    check_cancelled(cancelled, counters).map_err(|_| DuplicateReadError::Cancelled)
}

fn check_cancelled(
    cancelled: &AtomicBool,
    counters: &ScanCounters,
) -> std::result::Result<(), DuplicateScanError> {
    counters.cancellation_checks.fetch_add(1, Ordering::Relaxed);
    if cancelled.load(Ordering::SeqCst) {
        Err(DuplicateScanError::Cancelled)
    } else {
        Ok(())
    }
}

/// The copy to suggest keeping, adapted from Purge's `DuplicateKeeper`
/// (https://github.com/jithin-sabu/purge-app, commit 7ef669531addc5e8992104895dac23949c2b685f;
/// MIT License, Copyright (c) 2026 Jithin Sabu).
/// Only a suggestion: the user can choose another copy before anything moves.
/// Ranked by where it lives (real home, then Downloads/Desktop, then disposable),
/// then a canonical name over `… copy`/`… (1)`, then fewer folders, then the path.
pub(crate) fn suggested_keeper_index(paths: &[PathBuf]) -> Option<usize> {
    fn location_rank(path: &str) -> u8 {
        const DISPOSABLE: [&str; 12] = [
            "/library/caches/",
            "/caches/",
            "/.cache/",
            "/deriveddata/",
            "/library/developer/xcode/",
            "/node_modules/",
            "/.build/",
            "/build/",
            "/target/",
            "/.trash/",
            "/tmp/",
            "/.tmp/",
        ];
        let lower = path.to_lowercase();
        if DISPOSABLE.iter().any(|part| lower.contains(part)) {
            2
        } else if lower.contains("/downloads/") || lower.contains("/desktop/") {
            1
        } else {
            0
        }
    }
    // Purge's ` copy( \d+)?$` and ` \(\d+\)$`.
    fn copy_name_rank(stem: &str) -> u8 {
        let name = stem.to_lowercase();
        let digits =
            |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
        let numbered_copy = name
            .rsplit_once(" copy ")
            .is_some_and(|(_, number)| digits(number));
        let parenthesized = name
            .strip_suffix(')')
            .and_then(|rest| rest.rsplit_once(" ("))
            .is_some_and(|(_, number)| digits(number));
        u8::from(name.ends_with(" copy") || numbered_copy || parenthesized)
    }
    paths
        .iter()
        .enumerate()
        .min_by_key(|(_, path)| {
            let text = path.to_string_lossy();
            let stem = path
                .file_stem()
                .map(|stem| stem.to_string_lossy())
                .unwrap_or_default();
            (
                location_rank(&text),
                copy_name_rank(&stem),
                text.split('/').filter(|part| !part.is_empty()).count(),
                text.into_owned(),
            )
        })
        .map(|(index, _)| index)
}

fn build_duplicate_group(mut candidates: Vec<DuplicateCandidate>) -> Option<DuplicateGroup> {
    if candidates.len() < 2 {
        return None;
    }
    candidates.sort_by(|left, right| left.path.cmp(&right.path));
    candidates.dedup_by(|left, right| left.path == right.path);
    let paths: Vec<_> = candidates
        .iter()
        .map(|candidate| candidate.path.clone())
        .collect();
    if paths.len() < 2 {
        return None;
    }
    let keeper_index = suggested_keeper_index(&paths)?;
    let keeper_path = paths[keeper_index].clone();
    let file_size = candidates.get(keeper_index)?.identity.logical_size();
    let logical_wasted_bytes = file_size.saturating_mul(paths.len().saturating_sub(1) as u64);

    #[cfg(target_os = "macos")]
    let reclaimable_capacity = None;
    #[cfg(not(target_os = "macos"))]
    let reclaimable_capacity = Some(
        candidates
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != keeper_index)
            .map(|(_, candidate)| candidate.allocated_bytes)
            .sum(),
    );

    Some(DuplicateGroup {
        paths,
        keeper_path,
        candidates,
        keeper_index,
        file_size,
        logical_wasted_bytes,
        reclaimable_capacity,
    })
}

fn current_rss_bytes() -> Option<u64> {
    let system = sysinfo::System::new_all();
    sysinfo::get_current_pid()
        .ok()
        .and_then(|pid| system.process(pid))
        .map(sysinfo::Process::memory)
}

fn observe_open_fds(counters: &ScanCounters) {
    let Ok(entries) = std::fs::read_dir("/dev/fd") else {
        return;
    };
    let count = entries.filter_map(std::result::Result::ok).count() as u64;
    counters
        .max_observed_open_fds
        .fetch_max(count, Ordering::Relaxed);
}

impl Default for DuplicateFinder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_find_duplicates() {
        let temp_dir = TempDir::new().unwrap();

        // Create duplicate files
        let content = b"This is duplicate content";

        let file1 = temp_dir.path().join("file1.txt");
        let file2 = temp_dir.path().join("file2.txt");
        let file3 = temp_dir.path().join("unique.txt");

        std::fs::write(&file1, content).unwrap();
        std::fs::write(&file2, content).unwrap();
        std::fs::write(&file3, b"This is unique").unwrap();

        let finder = DuplicateFinder::new();
        let duplicates = finder
            .find_duplicates(&[temp_dir.path().to_path_buf()], 1)
            .unwrap();

        assert_eq!(duplicates.len(), 1);
        assert_eq!(duplicates[0].len(), 2);
    }

    #[test]
    fn consent_guarded_places_are_never_opened() {
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(temp_dir.path().join("guarded.jpg"), vec![7u8; 4096]).unwrap();
        let locked = crate::scanner::consent_guarded::LockedGuardedFolders::create(temp_dir.path());
        for finder in [
            DuplicateFinder::new(),
            DuplicateFinder::new().personal_files_excluding(Default::default()),
        ] {
            let report = finder
                .find_duplicates_controlled(
                    &[temp_dir.path().to_path_buf()],
                    1,
                    &AtomicBool::new(false),
                )
                .unwrap();
            assert!(
                report.groups.is_empty(),
                "copies inside a guarded place were read"
            );
            assert_eq!(
                report.metrics.files_unreadable, 0,
                "a locked guarded folder was opened"
            );
        }
        locked.assert_walk_never_opened(temp_dir.path());
    }

    #[cfg(unix)]
    #[test]
    fn hard_link_aliases_are_not_counted_as_independent_duplicate_capacity() {
        use std::os::unix::fs::MetadataExt;

        let temp = TempDir::new().unwrap();
        let keeper = temp.path().join("keeper.bin");
        let independent = temp.path().join("independent.bin");
        let alias = temp.path().join("keeper-alias.bin");
        std::fs::write(&keeper, b"same bytes").unwrap();
        std::fs::write(&independent, b"same bytes").unwrap();
        std::fs::hard_link(&keeper, &alias).unwrap();

        let groups = DuplicateFinder::new()
            .find_duplicates(&[temp.path().to_path_buf()], 1)
            .unwrap();

        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].len(), 2, "one inode must appear only once");
        let identities: HashSet<_> = groups[0]
            .iter()
            .map(|path| {
                let metadata = std::fs::metadata(path).unwrap();
                (metadata.dev(), metadata.ino())
            })
            .collect();
        assert_eq!(identities.len(), 2);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn apfs_clone_groups_do_not_claim_unmeasured_reclaimable_capacity() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let temp = TempDir::new().unwrap();
        let keeper = temp.path().join("keeper.bin");
        let clone = temp.path().join("clone.bin");
        let independent = temp.path().join("independent.bin");
        std::fs::write(&keeper, vec![0x5a; 128 * 1024]).unwrap();
        std::fs::write(&independent, vec![0x5a; 128 * 1024]).unwrap();
        let keeper_c = CString::new(keeper.as_os_str().as_bytes()).unwrap();
        let clone_c = CString::new(clone.as_os_str().as_bytes()).unwrap();
        // SAFETY: both C strings remain alive for the call and point to
        // synthetic fixture paths. clonefile does not follow a shell.
        let status = unsafe { libc::clonefile(keeper_c.as_ptr(), clone_c.as_ptr(), 0) };
        assert_eq!(status, 0, "fixture volume must support APFS clonefile");

        let report = DuplicateFinder::new()
            .find_duplicates_controlled(&[temp.path().to_path_buf()], 1, &AtomicBool::new(false))
            .unwrap();

        assert_eq!(report.groups.len(), 1);
        assert_eq!(report.groups[0].paths.len(), 3);
        assert_eq!(report.groups[0].logical_wasted_bytes, 256 * 1024);
        assert_eq!(report.groups[0].reclaimable_capacity, None);
    }

    #[test]
    fn equal_size_candidates_use_fingerprint_before_selective_full_hash() {
        let temp = TempDir::new().unwrap();
        std::fs::write(temp.path().join("copy-a.bin"), b"AAAA").unwrap();
        std::fs::write(temp.path().join("copy-b.bin"), b"AAAA").unwrap();
        std::fs::write(temp.path().join("different.bin"), b"BBBB").unwrap();

        let report = DuplicateFinder::new()
            .find_duplicates_controlled(&[temp.path().to_path_buf()], 1, &AtomicBool::new(false))
            .unwrap();

        assert_eq!(report.groups.len(), 1);
        assert_eq!(report.metrics.cheap_fingerprints, 3);
        assert_eq!(report.metrics.full_hashes, 2);
        assert!(report.metrics.cancellation_checks >= 8);
        assert!(report.metrics.max_observed_open_fds.is_some());
    }

    #[test]
    fn controlled_scan_honors_pre_cancel_without_hashing() {
        let temp = TempDir::new().unwrap();
        std::fs::write(temp.path().join("copy-a.bin"), b"same").unwrap();
        std::fs::write(temp.path().join("copy-b.bin"), b"same").unwrap();
        let cancelled = AtomicBool::new(true);

        let error = DuplicateFinder::new()
            .find_duplicates_controlled(&[temp.path().to_path_buf()], 1, &cancelled)
            .unwrap_err();

        assert!(matches!(error, DuplicateScanError::Cancelled));
    }

    #[cfg(unix)]
    #[test]
    fn hashing_rejects_candidate_replaced_by_symlink_after_enumeration() {
        use std::os::unix::fs::symlink;

        let temp = TempDir::new().unwrap();
        let candidate_path = temp.path().join("candidate.bin");
        let original = temp.path().join("original.bin");
        std::fs::write(&candidate_path, b"candidate bytes").unwrap();
        let candidate = DuplicateCandidate::capture(candidate_path.clone()).unwrap();
        std::fs::rename(&candidate_path, &original).unwrap();
        symlink(&original, &candidate_path).unwrap();

        let error = DuplicateFinder::new()
            .compute_quick_hash_controlled(
                &candidate,
                &AtomicBool::new(false),
                &ScanCounters::default(),
            )
            .expect_err("hashing must not follow a swapped final-component symlink");

        assert!(matches!(
            error,
            DuplicateReadError::Invalidated | DuplicateReadError::Io
        ));
    }

    #[cfg(unix)]
    #[test]
    fn hashing_rejects_intermediate_symlink_even_when_target_is_same_inode() {
        use std::os::unix::fs::symlink;

        let temp = TempDir::new().unwrap();
        let root = temp.path().join("approved");
        let original_parent = root.join("inside");
        let outside = temp.path().join("outside");
        std::fs::create_dir_all(&original_parent).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let lexical = original_parent.join("candidate.bin");
        std::fs::write(&lexical, b"same inode bytes").unwrap();
        let candidate = DuplicateCandidate::capture_in_root(lexical.clone(), &root).unwrap();
        std::fs::hard_link(&lexical, outside.join("candidate.bin")).unwrap();
        std::fs::rename(&original_parent, root.join("original-parent")).unwrap();
        symlink(&outside, &original_parent).unwrap();

        let result = DuplicateFinder::new().compute_quick_hash_controlled(
            &candidate,
            &AtomicBool::new(false),
            &ScanCounters::default(),
        );

        assert!(matches!(result, Err(DuplicateReadError::Invalidated)));
    }

    #[test]
    fn large_full_hash_cancels_between_chunks() {
        use std::sync::Arc;

        let temp = TempDir::new().unwrap();
        let path = temp.path().join("large.bin");
        let file = File::create(&path).unwrap();
        file.set_len(QUICK_HASH_THRESHOLD + 8 * 1024 * 1024)
            .unwrap();
        let candidate = DuplicateCandidate::capture(path).unwrap();
        let cancelled = Arc::new(AtomicBool::new(false));
        let observer_cancelled = Arc::clone(&cancelled);
        let finder = DuplicateFinder::new().with_hash_chunk_observer(move |chunk_index| {
            if chunk_index == 1 {
                observer_cancelled.store(true, Ordering::SeqCst);
            }
        });
        let counters = ScanCounters::default();

        let result = finder.compute_hash_controlled(&candidate, &cancelled, &counters);

        assert!(matches!(result, Err(DuplicateReadError::Cancelled)));
        assert!(counters.cancellation_checks.load(Ordering::Relaxed) >= 2);
    }

    #[test]
    fn scan_metrics_sample_open_descriptors_during_hashing() {
        use std::sync::Arc;

        let temp = TempDir::new().unwrap();
        std::fs::write(temp.path().join("copy-a.bin"), b"same bytes").unwrap();
        std::fs::write(temp.path().join("copy-b.bin"), b"same bytes").unwrap();
        let sampled_while_candidate_open = Arc::new(AtomicU64::new(0));
        let observed = Arc::clone(&sampled_while_candidate_open);

        let report = DuplicateFinder::new()
            .with_open_fd_sample_observer(move |sample| {
                observed.fetch_max(sample, Ordering::Relaxed);
            })
            .find_duplicates_controlled(&[temp.path().to_path_buf()], 1, &AtomicBool::new(false))
            .unwrap();

        let open_window_sample = sampled_while_candidate_open.load(Ordering::Relaxed);
        assert!(open_window_sample > 0, "candidate-open observer must run");
        assert!(report.metrics.max_observed_open_fds.unwrap() >= open_window_sample);
    }

    #[test]
    fn scan_metrics_sample_open_descriptors_during_directory_traversal() {
        let temp = TempDir::new().unwrap();
        let mut directory = temp.path().to_path_buf();
        for depth in 1..=32_u8 {
            std::fs::write(
                directory.join(format!("unique-{depth}.bin")),
                vec![depth; depth as usize],
            )
            .unwrap();
            directory = directory.join(format!("level-{depth}"));
            std::fs::create_dir(&directory).unwrap();
        }
        let report = DuplicateFinder::new()
            .find_duplicates_controlled(&[temp.path().to_path_buf()], 1, &AtomicBool::new(false))
            .unwrap();

        assert!(report.groups.is_empty());
        // The walk holds no folder open between steps. The count is process-wide and other
        // tests run alongside, so only that a sample was taken is checked.
        assert!(
            report
                .metrics
                .max_observed_open_fds
                .is_some_and(|open| open > 0),
            "the traversal samples open descriptors"
        );
    }

    /// Opt-in performance fixture. Run with
    /// `cargo test duplicate_scan_10k_performance_harness -- --ignored --nocapture`.
    #[test]
    #[ignore = "10k synthetic performance harness"]
    fn duplicate_scan_10k_performance_harness() {
        let temp = TempDir::new().unwrap();
        for index in 0..10_000_u32 {
            std::fs::write(
                temp.path().join(format!("file-{index:05}.bin")),
                index.to_le_bytes(),
            )
            .unwrap();
        }

        let report = DuplicateFinder::new()
            .find_duplicates_controlled(&[temp.path().to_path_buf()], 1, &AtomicBool::new(false))
            .unwrap();

        eprintln!("10k duplicate metrics: {:?}", report.metrics);
        assert_eq!(report.metrics.files_seen, 10_000);
        assert_eq!(report.metrics.cheap_fingerprints, 10_000);
        assert!(report.metrics.rss_start_bytes.is_some());
        assert!(report.metrics.rss_end_bytes.is_some());
        assert!(report.metrics.max_observed_open_fds.is_some());
        assert!(report.metrics.cancellation_checks >= 20_000);
    }

    /// Opt-in soak/cancellation fixture. Run with
    /// `cargo test duplicate_scan_100k_soak_harness -- --ignored --nocapture`.
    #[test]
    #[ignore = "100k synthetic soak/cancellation harness"]
    fn duplicate_scan_100k_soak_harness() {
        use std::sync::Arc;

        let temp = TempDir::new().unwrap();
        for index in 0..100_000_u32 {
            std::fs::write(
                temp.path().join(format!("file-{index:06}.bin")),
                index.to_le_bytes(),
            )
            .unwrap();
        }

        let root = temp.path().to_path_buf();
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);
        let rss_start = current_rss_bytes();
        let fd_start = std::fs::read_dir("/dev/fd")
            .ok()
            .map(|entries| entries.count());
        let started = Instant::now();
        let worker = std::thread::spawn(move || {
            DuplicateFinder::new().find_duplicates_controlled(&[root], 1, &worker_cancelled)
        });
        std::thread::sleep(std::time::Duration::from_millis(10));
        cancelled.store(true, Ordering::SeqCst);
        let result = worker.join().unwrap();
        let rss_end = current_rss_bytes();
        let fd_end = std::fs::read_dir("/dev/fd")
            .ok()
            .map(|entries| entries.count());

        eprintln!(
            "100k cancellation metrics: elapsed_ms={} rss_start={rss_start:?} rss_end={rss_end:?} fd_start={fd_start:?} fd_end={fd_end:?}",
            started.elapsed().as_millis()
        );
        assert!(matches!(result, Err(DuplicateScanError::Cancelled)));
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        if let (Some(before), Some(after)) = (fd_start, fd_end) {
            assert!(after <= before.saturating_add(4));
        }
    }

    #[test]
    fn test_quick_hash_identical_files_match() {
        let temp_dir = TempDir::new().unwrap();
        // Create two identical files larger than QUICK_HASH_THRESHOLD
        let size = (QUICK_HASH_THRESHOLD + 1) as usize;
        let content: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();

        let file1 = temp_dir.path().join("dup_a.bin");
        let file2 = temp_dir.path().join("dup_b.bin");
        std::fs::write(&file1, &content).unwrap();
        std::fs::write(&file2, &content).unwrap();

        let finder = DuplicateFinder::new();
        let h1 = finder.compute_quick_hash(&file1).unwrap();
        let h2 = finder.compute_quick_hash(&file2).unwrap();
        assert_eq!(
            h1, h2,
            "identical files must produce identical quick hashes"
        );
    }

    #[test]
    fn test_quick_hash_mid_difference_detected() {
        let temp_dir = TempDir::new().unwrap();
        let size = (QUICK_HASH_THRESHOLD + 1) as usize;
        let content_a: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
        let mut content_b = content_a.clone();

        // Flip a byte in the middle region — first and last 64KB are identical
        let mid = size / 2;
        content_b[mid] = content_b[mid].wrapping_add(1);

        let file_a = temp_dir.path().join("mid_a.bin");
        let file_b = temp_dir.path().join("mid_b.bin");
        std::fs::write(&file_a, &content_a).unwrap();
        std::fs::write(&file_b, &content_b).unwrap();

        let finder = DuplicateFinder::new();
        let h_a = finder.compute_quick_hash(&file_a).unwrap();
        let h_b = finder.compute_quick_hash(&file_b).unwrap();
        assert_ne!(
            h_a, h_b,
            "files differing in the middle region must produce different quick hashes"
        );
    }

    #[test]
    fn test_quick_hash_small_file_no_panic() {
        let temp_dir = TempDir::new().unwrap();
        // File smaller than a single chunk — should not panic or error
        let file = temp_dir.path().join("tiny.bin");
        std::fs::write(&file, b"small").unwrap();

        let finder = DuplicateFinder::new();
        let result = finder.compute_quick_hash(&file);
        assert!(
            result.is_ok(),
            "quick hash must handle tiny files gracefully"
        );
    }

    #[test]
    fn test_quick_hash_different_sizes_differ() {
        let temp_dir = TempDir::new().unwrap();
        // Same content prefix but different sizes → different hash (size is mixed in)
        let file_a = temp_dir.path().join("size_a.bin");
        let file_b = temp_dir.path().join("size_b.bin");
        std::fs::write(&file_a, vec![0xAA; 1000]).unwrap();
        std::fs::write(&file_b, vec![0xAA; 2000]).unwrap();

        let finder = DuplicateFinder::new();
        let h_a = finder.compute_quick_hash(&file_a).unwrap();
        let h_b = finder.compute_quick_hash(&file_b).unwrap();
        assert_ne!(h_a, h_b);
    }

    // ── Bloom filter tests ─────────────────────────────────────────

    #[test]
    fn test_bloom_filter_no_false_negatives() {
        let mut bf = BloomFilter::new(1000, 0.01);
        let values: Vec<u64> = (0..500).collect();
        for &v in &values {
            bf.insert(v);
        }
        for &v in &values {
            assert!(
                bf.contains(v),
                "bloom filter must not produce false negatives"
            );
        }
    }

    #[test]
    fn test_bloom_filter_low_fpr() {
        let mut bf = BloomFilter::new(10_000, 0.01);
        for i in 0..10_000u64 {
            bf.insert(i);
        }
        // Test 10_000 values that were NOT inserted
        let false_positives = (10_000..20_000u64).filter(|&v| bf.contains(v)).count();
        // With 1% target FPR, allow up to 3% to account for statistical variance
        assert!(
            false_positives < 300,
            "false positive rate too high: {false_positives}/10000"
        );
    }

    #[test]
    fn test_mmap_hash_matches_buffered_hash() {
        // Create a file above QUICK_HASH_THRESHOLD so compute_hash uses mmap.
        // Verify it produces the same hash as a known SHA-256.
        let temp_dir = TempDir::new().unwrap();
        let size = (QUICK_HASH_THRESHOLD + 1) as usize;
        let content: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();

        let file_path = temp_dir.path().join("large.bin");
        std::fs::write(&file_path, &content).unwrap();

        // Compute expected hash directly with sha2
        use sha2::{Digest, Sha256};
        let expected = hex::encode(Sha256::digest(&content));

        let finder = DuplicateFinder::new();
        let actual = finder.compute_hash(&file_path).unwrap();
        assert_eq!(actual, expected, "mmap hash must match reference SHA-256");
    }

    #[test]
    fn test_mmap_hash_identical_large_files_detected_as_duplicates() {
        let temp_dir = TempDir::new().unwrap();
        let size = (QUICK_HASH_THRESHOLD + 1) as usize;
        let content: Vec<u8> = (0..size).map(|i| (i % 173) as u8).collect();

        let file_a = temp_dir.path().join("dup_large_a.bin");
        let file_b = temp_dir.path().join("dup_large_b.bin");
        std::fs::write(&file_a, &content).unwrap();
        std::fs::write(&file_b, &content).unwrap();

        let finder = DuplicateFinder::new();
        let dupes = finder
            .find_duplicates(&[temp_dir.path().to_path_buf()], 1)
            .unwrap();

        assert_eq!(dupes.len(), 1);
        assert_eq!(dupes[0].len(), 2);
    }

    // ── Property-based tests (proptest) ─────────────────────────────

    use proptest::prelude::*;

    /// Generate a byte payload of bounded size for fast proptest fs work.
    /// 8 KB ceiling keeps the whole suite well under 1 s on SSDs while still
    /// exercising the small-file (buffered-hash) code path meaningfully.
    fn small_payload() -> impl Strategy<Value = Vec<u8>> {
        proptest::collection::vec(any::<u8>(), 1..8192)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(16))]

        /// Determinism: the same byte content written to two files must
        /// produce identical quick hashes, regardless of the concrete payload.
        #[test]
        fn prop_quick_hash_is_content_deterministic(payload in small_payload()) {
            let temp_dir = TempDir::new().unwrap();
            let a = temp_dir.path().join("a.bin");
            let b = temp_dir.path().join("b.bin");
            std::fs::write(&a, &payload).unwrap();
            std::fs::write(&b, &payload).unwrap();
            let finder = DuplicateFinder::new();
            let ha = finder.compute_quick_hash(&a).unwrap();
            let hb = finder.compute_quick_hash(&b).unwrap();
            prop_assert_eq!(ha, hb);
        }

        /// Size-sensitivity: two files with identical prefix but different
        /// total size must produce different quick hashes (file size is mixed
        /// into the digest — see `compute_quick_hash`).
        #[test]
        fn prop_quick_hash_differs_on_size(
            prefix in proptest::collection::vec(any::<u8>(), 32..512),
            extra in 1usize..256,
        ) {
            let temp_dir = TempDir::new().unwrap();
            let a = temp_dir.path().join("a.bin");
            let b = temp_dir.path().join("b.bin");
            let mut longer = prefix.clone();
            longer.extend(std::iter::repeat_n(0u8, extra));
            std::fs::write(&a, &prefix).unwrap();
            std::fs::write(&b, &longer).unwrap();
            let finder = DuplicateFinder::new();
            let ha = finder.compute_quick_hash(&a).unwrap();
            let hb = finder.compute_quick_hash(&b).unwrap();
            prop_assert_ne!(ha, hb);
        }

        /// `find_duplicates` output invariants over an arbitrary fixture:
        ///   (a) every returned group has ≥ 2 members (no singletons)
        ///   (b) every path in a group has identical file size
        ///   (c) all paths in a group are distinct (no path appears twice)
        ///   (d) files below `min_size` never appear in any group
        #[test]
        fn prop_find_duplicates_invariants(
            payload in small_payload(),
            duplicate_count in 2usize..6,
            unique_count in 0usize..4,
            min_size in 1u64..64,
        ) {
            let temp_dir = TempDir::new().unwrap();

            // Write `duplicate_count` identical files.
            for i in 0..duplicate_count {
                std::fs::write(
                    temp_dir.path().join(format!("dup_{i}.bin")),
                    &payload,
                ).unwrap();
            }
            // Write `unique_count` distinct files (prefix byte disambiguates).
            for i in 0..unique_count {
                let mut distinct = payload.clone();
                distinct.insert(0, (i as u8).wrapping_add(0x80));
                std::fs::write(
                    temp_dir.path().join(format!("uniq_{i}.bin")),
                    &distinct,
                ).unwrap();
            }

            let finder = DuplicateFinder::new();
            let groups = finder
                .find_duplicates(&[temp_dir.path().to_path_buf()], min_size)
                .unwrap();

            for group in &groups {
                // (a)
                prop_assert!(group.len() >= 2, "no singleton groups allowed");

                // (b) and (d): all same size, all ≥ min_size
                let sizes: Vec<u64> = group
                    .iter()
                    .map(|p| std::fs::metadata(p).unwrap().len())
                    .collect();
                let first = sizes[0];
                prop_assert!(sizes.iter().all(|&s| s == first));
                prop_assert!(first >= min_size);

                // (c) no duplicated PathBuf within a group
                let mut seen = std::collections::HashSet::new();
                for p in group {
                    prop_assert!(seen.insert(p.clone()), "duplicate path in group: {p:?}");
                }
            }
        }

        /// `group_by_size` invariant: every path placed under a key has a
        /// filesystem size exactly equal to that key, and the key is ≥ min_size.
        /// Bloom false-positives may leave single-path buckets, which is OK —
        /// `find_duplicates` filters those out downstream.
        #[test]
        fn prop_group_by_size_buckets_match_key(
            sizes in proptest::collection::vec(1u64..256, 2..8),
            min_size in 1u64..32,
        ) {
            let temp_dir = TempDir::new().unwrap();
            for (i, &sz) in sizes.iter().enumerate() {
                std::fs::write(
                    temp_dir.path().join(format!("f_{i}.bin")),
                    vec![0u8; sz as usize],
                ).unwrap();
            }

            let finder = DuplicateFinder::new();
            let groups = finder.group_by_size(&[temp_dir.path().to_path_buf()], min_size);

            for (size_key, paths) in &groups {
                prop_assert!(*size_key >= min_size);
                for p in paths {
                    let actual = std::fs::metadata(p).unwrap().len();
                    prop_assert_eq!(actual, *size_key);
                }
            }
        }
    }

    #[test]
    fn test_bloom_group_by_size_finds_duplicates() {
        // Verify the two-pass bloom approach still correctly groups duplicates
        let temp_dir = TempDir::new().unwrap();

        // 3 files of size 100, 2 files of size 200, 1 file of size 300
        for i in 0..3 {
            std::fs::write(
                temp_dir.path().join(format!("s100_{i}.bin")),
                vec![0u8; 100],
            )
            .unwrap();
        }
        for i in 0..2 {
            std::fs::write(
                temp_dir.path().join(format!("s200_{i}.bin")),
                vec![0u8; 200],
            )
            .unwrap();
        }
        std::fs::write(temp_dir.path().join("s300_0.bin"), vec![0u8; 300]).unwrap();

        let finder = DuplicateFinder::new();
        let groups = finder.group_by_size(&[temp_dir.path().to_path_buf()], 1);

        // size=100 group (3 files), size=200 group (2 files). size=300 is unique → excluded.
        assert_eq!(groups.len(), 2);
        assert!(groups.values().all(|v| v.len() >= 2));
        assert!(!groups.contains_key(&300));
    }

    // Purge `DuplicateKeeperTests` (MIT, purge-app@7ef6695), same inputs and keepers.
    fn suggested<'a>(paths: &[&'a str]) -> Option<&'a str> {
        let owned: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
        suggested_keeper_index(&owned).map(|index| paths[index])
    }

    #[test]
    fn keeper_purge_keeps_the_real_home_over_a_download() {
        assert_eq!(
            suggested(&[
                "/Users/x/Downloads/snapshot.sqlite",
                "/Users/x/Documents/grocery/App/Resources/snapshot.sqlite"
            ]),
            Some("/Users/x/Documents/grocery/App/Resources/snapshot.sqlite")
        );
    }

    #[test]
    fn keeper_purge_keeps_the_real_home_over_a_build_artifact() {
        assert_eq!(
            suggested(&[
                "/Users/x/Documents/grocery/App/Resources/snapshot.sqlite",
                "/Users/x/Documents/grocery/DerivedData/Build/snapshot.sqlite",
                "/Users/x/Documents/grocery/App/node_modules/pkg/snapshot.sqlite",
            ]),
            Some("/Users/x/Documents/grocery/App/Resources/snapshot.sqlite")
        );
    }

    #[test]
    fn keeper_purge_prefers_a_download_over_a_cache() {
        assert_eq!(
            suggested(&[
                "/Users/x/Library/Caches/app/snapshot.sqlite",
                "/Users/x/Downloads/snapshot.sqlite"
            ]),
            Some("/Users/x/Downloads/snapshot.sqlite")
        );
    }

    #[test]
    fn keeper_purge_keeps_the_canonical_name_over_a_copy() {
        assert_eq!(
            suggested(&[
                "/Users/x/Documents/snapshot copy.sqlite",
                "/Users/x/Documents/snapshot.sqlite",
                "/Users/x/Documents/snapshot copy 2.sqlite",
            ]),
            Some("/Users/x/Documents/snapshot.sqlite")
        );
    }

    #[test]
    fn keeper_purge_treats_a_parenthesized_number_as_a_copy() {
        assert_eq!(
            suggested(&[
                "/Users/x/Documents/report (1).pdf",
                "/Users/x/Documents/report.pdf"
            ]),
            Some("/Users/x/Documents/report.pdf")
        );
    }

    #[test]
    fn keeper_purge_breaks_ties_deterministically() {
        let paths = [
            "/Users/x/Documents/b/snapshot.sqlite",
            "/Users/x/Documents/a/snapshot.sqlite",
        ];
        assert_eq!(
            suggested(&paths),
            Some("/Users/x/Documents/a/snapshot.sqlite")
        );
        let reversed = [paths[1], paths[0]];
        assert_eq!(
            suggested(&reversed),
            Some("/Users/x/Documents/a/snapshot.sqlite")
        );
    }

    #[test]
    fn keeper_purge_empty_group_has_no_keeper() {
        assert_eq!(suggested_keeper_index(&[]), None);
    }
}
