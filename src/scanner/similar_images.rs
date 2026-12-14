//! Similar Images Scanner
//!
//! Detects visually similar images using perceptual hashing (dHash).
//! Unlike exact-duplicate detection (SHA-256), perceptual hashes find images
//! that *look* alike — resized copies, re-compressed JPEGs, screenshots of
//! the same scene, etc.
//!
//! Algorithm (Difference Hash / dHash):
//! 1. Resize image to 9×8 grayscale
//! 2. Compare adjacent pixels horizontally → 8×8 = 64-bit hash
//! 3. Hamming distance between hashes indicates visual similarity

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(test)]
use std::sync::Arc;

use anyhow::{Context, Result};
use image::imageops::FilterType;
use image::GenericImageView;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tracing::{debug, info, warn};

use crate::cleaner::FileIdentity;

// ── Data structures ─────────────────────────────────────────────────

/// Configuration for the similar-image scan
#[derive(Debug, Clone, PartialEq)]
pub struct SimilarImageConfig {
    /// Maximum Hamming distance to consider "similar" (0 = identical, ≤10 recommended)
    pub threshold: u32,
    /// Minimum file size in bytes (skip tiny thumbnails)
    pub min_size: u64,
    /// Maximum file size in bytes (skip huge RAW files for speed)
    pub max_size: u64,
    /// Maximum number of files to process (safety limit)
    pub max_files: usize,
}

impl Default for SimilarImageConfig {
    fn default() -> Self {
        Self {
            threshold: 8,
            min_size: 10 * 1024,        // 10 KB
            max_size: 50 * 1024 * 1024, // 50 MB
            max_files: 50_000,
        }
    }
}

/// Information about one image in a similarity group
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimilarImageInfo {
    pub path: PathBuf,
    pub size: u64,
    pub width: u32,
    pub height: u32,
    /// 64-bit perceptual hash (hex-encoded for display)
    pub phash: String,
    #[serde(skip)]
    pub(crate) identity: Option<FileIdentity>,
    #[serde(skip)]
    pub(crate) content_digest: Option<[u8; 32]>,
}

/// A group of images that look alike
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimilarImageGroup {
    /// Images ordered by pixel count, then file size descending, then path ascending.
    /// The first is a suggested keeper, not a proven original or quality assessment.
    pub images: Vec<SimilarImageInfo>,
    /// Aggregate size of all images in the group
    pub total_size: u64,
    /// Logical size of non-keeper candidates; not space already reclaimed.
    pub recoverable_size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SimilarImageFailureReason {
    ReadFailed,
    ChangedOrUnavailable,
    DecodeFailed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimilarImageIssue {
    pub display_name: String,
    pub reason: SimilarImageFailureReason,
}

/// Result of a similar-images scan
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimilarImagesResult {
    pub groups: Vec<SimilarImageGroup>,
    pub total_images_scanned: usize,
    pub total_images_failed: usize,
    pub total_files_unverified: usize,
    pub issues: Vec<SimilarImageIssue>,
    pub file_limit: usize,
    pub file_limit_reached: bool,
    pub total_groups: usize,
    pub total_similar_images: usize,
    pub total_recoverable_size: u64,
    pub scan_duration_ms: u64,
}

// ── Scanner ─────────────────────────────────────────────────────────

#[cfg(test)]
type CollectionObserver = Arc<dyn Fn(CollectionStage, &Path) + Send + Sync>;

/// Scanner that finds visually similar images via perceptual hashing (dHash)
pub struct SimilarImageScanner {
    config: SimilarImageConfig,
    #[cfg(test)]
    collection_observer: Option<CollectionObserver>,
    #[cfg(test)]
    read_chunk_observer: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    #[cfg(test)]
    post_collect_observer: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Default for SimilarImageScanner {
    fn default() -> Self {
        Self::new(SimilarImageConfig::default())
    }
}

impl SimilarImageScanner {
    pub fn new(config: SimilarImageConfig) -> Self {
        Self {
            config,
            #[cfg(test)]
            collection_observer: None,
            #[cfg(test)]
            read_chunk_observer: None,
            #[cfg(test)]
            post_collect_observer: None,
        }
    }

    /// Scan given directories for similar images
    pub fn scan(&self, paths: &[PathBuf]) -> Result<SimilarImagesResult> {
        self.scan_controlled(paths, &AtomicBool::new(false))
    }

    /// Scan with cooperative cancellation across traversal and every bounded
    /// content read. Candidate bytes are decoded only after an O_NOFOLLOW
    /// descriptor has been identity-checked against the enumerated object.
    pub(crate) fn scan_controlled(
        &self,
        paths: &[PathBuf],
        cancelled: &AtomicBool,
    ) -> Result<SimilarImagesResult> {
        let start = std::time::Instant::now();
        info!(
            "Starting similar images scan (threshold={})",
            self.config.threshold
        );
        if self.config.max_files == 0 {
            anyhow::bail!("similar image file limit must be greater than zero");
        }

        // 1. Collect image file paths
        let collection = self.collect_image_candidates(paths, cancelled)?;
        #[cfg(test)]
        if let Some(observer) = &self.post_collect_observer {
            observer();
        }
        ensure_not_cancelled(cancelled)?;
        let ImageCollection {
            candidates: image_candidates,
            total_files_unverified,
            mut issues,
            file_limit_reached,
        } = collection;
        info!("Found {} image files to analyze", image_candidates.len());

        if image_candidates.is_empty() {
            return Ok(SimilarImagesResult {
                groups: Vec::new(),
                total_images_scanned: 0,
                total_images_failed: 0,
                total_files_unverified,
                issues,
                file_limit: self.config.max_files,
                file_limit_reached,
                total_groups: 0,
                total_similar_images: 0,
                total_recoverable_size: 0,
                scan_duration_ms: start.elapsed().as_millis() as u64,
            });
        }

        // 2. Compute perceptual hashes sequentially. A single bounded image
        // buffer keeps memory independent of candidate count and permits a
        // cancellation check every 64 KiB.
        let mut hashed_images = Vec::with_capacity(image_candidates.len());
        let mut total_images_failed = 0;
        for candidate in &image_candidates {
            ensure_not_cancelled(cancelled)?;
            match self.compute_hash_controlled(candidate, cancelled) {
                Ok(hashed) => hashed_images.push(hashed),
                Err(error) if is_cancelled(cancelled) => return Err(error),
                Err(error) => {
                    debug!("Skipping image candidate: {error}");
                    total_images_failed += 1;
                    if issues.len() < 100 {
                        issues.push(SimilarImageIssue {
                            display_name: similar_image_display_name(&candidate.path),
                            reason: similar_image_failure_reason(&error),
                        });
                    }
                }
            }
        }

        info!("Successfully hashed {} images", hashed_images.len());

        // 3. Group by similarity
        let groups = self.group_similar(&hashed_images);

        let total_similar: usize = groups.iter().map(|g| g.images.len()).sum();
        let total_recoverable: u64 = groups.iter().map(|g| g.recoverable_size).sum();
        let duration_ms = start.elapsed().as_millis() as u64;

        info!(
            "Found {} groups with {} similar images, recoverable: {} bytes in {}ms",
            groups.len(),
            total_similar,
            total_recoverable,
            duration_ms
        );

        Ok(SimilarImagesResult {
            total_images_scanned: hashed_images.len(),
            total_images_failed,
            total_files_unverified,
            issues,
            file_limit: self.config.max_files,
            file_limit_reached,
            total_groups: groups.len(),
            total_similar_images: total_similar,
            total_recoverable_size: total_recoverable,
            groups,
            scan_duration_ms: duration_ms,
        })
    }

    // ── Path collection ─────────────────────────────────────────────

    fn collect_image_candidates(
        &self,
        paths: &[PathBuf],
        cancelled: &AtomicBool,
    ) -> Result<ImageCollection> {
        let mut collection = ImageCollection::default();

        for root in paths {
            ensure_not_cancelled(cancelled)?;
            let Ok(root_metadata) = std::fs::symlink_metadata(root) else {
                continue;
            };
            if root_metadata.file_type().is_symlink() || !root_metadata.is_dir() {
                continue;
            }
            let Ok(canonical_root) = root.canonicalize() else {
                continue;
            };
            let root_identity = FileIdentity::from_metadata(&root_metadata);
            for entry in
                crate::scanner::consent_guarded::GuardedWalk::new(root).filter_entry(|entry| {
                    entry.depth() == 0 || !is_photos_library_component(entry.file_name())
                })
            {
                ensure_not_cancelled(cancelled)?;
                let entry = match entry {
                    Ok(entry) => entry,
                    // A folder the walk cannot open (permission denied, gone) is reported as
                    // not checked; it never fails the scan of everything around it.
                    Err(error) => {
                        let path = error
                            .path()
                            .map(Path::to_path_buf)
                            .unwrap_or_else(|| root.clone());
                        collection.record_issue(&path, error.into());
                        continue;
                    }
                };
                if !entry.file_type().is_file() {
                    continue;
                }

                let path = entry.path();

                // Check extension
                if !is_image_extension(path) {
                    continue;
                }

                // Check size
                #[cfg(test)]
                if let Some(observer) = &self.collection_observer {
                    observer(CollectionStage::BeforeMetadata, path);
                }
                let meta = match entry.metadata() {
                    Ok(meta) => meta,
                    Err(error) => {
                        collection.record_issue(path, error.into());
                        continue;
                    }
                };
                let size = meta.len();
                // An empty file is not an image; it must not use up the file limit.
                if size == 0 || size < self.config.min_size || size > self.config.max_size {
                    continue;
                }
                #[cfg(test)]
                if let Some(observer) = &self.collection_observer {
                    observer(CollectionStage::BeforeCanonicalize, path);
                }
                let canonical_path = match path.canonicalize() {
                    Ok(path) => path,
                    Err(error) => {
                        collection.record_issue(path, error.into());
                        continue;
                    }
                };
                if !canonical_path.starts_with(&canonical_root) {
                    continue;
                }
                let identity = FileIdentity::from_metadata(&meta);
                if identity.is_file() {
                    if collection.candidates.len() == self.config.max_files {
                        collection.file_limit_reached = true;
                        warn!(
                            "Reached max file limit ({}), stopping collection",
                            self.config.max_files
                        );
                        return Ok(collection);
                    }
                    collection.candidates.push(SimilarImageCandidate {
                        path: canonical_path,
                        identity,
                        canonical_root: canonical_root.clone(),
                        root_identity: root_identity.clone(),
                    });
                }
            }
        }

        Ok(collection)
    }

    // ── Perceptual hashing (dHash) ──────────────────────────────────

    fn compute_hash_controlled(
        &self,
        candidate: &SimilarImageCandidate,
        cancelled: &AtomicBool,
    ) -> Result<HashedImage> {
        let mut file = open_verified_candidate(candidate)?;
        let meta = file.metadata().context("Cannot stat selected image")?;
        let capacity = usize::try_from(meta.len())
            .unwrap_or(0)
            .min(4 * 1024 * 1024);
        let mut bytes = Vec::with_capacity(capacity);
        let mut buffer = [0_u8; 64 * 1024];
        let mut digest = Sha256::new();
        #[cfg(test)]
        let mut chunk_index = 0;
        loop {
            #[cfg(test)]
            if let Some(observer) = &self.read_chunk_observer {
                observer(chunk_index);
            }
            ensure_not_cancelled(cancelled)?;
            let read = file
                .read(&mut buffer)
                .context("Cannot read selected image")?;
            if read == 0 {
                break;
            }
            bytes.extend_from_slice(&buffer[..read]);
            digest.update(&buffer[..read]);
            #[cfg(test)]
            {
                chunk_index += 1;
            }
        }
        ensure_not_cancelled(cancelled)?;
        let after = file
            .metadata()
            .context("Cannot revalidate selected image")?;
        if FileIdentity::from_metadata(&after) != candidate.identity {
            anyhow::bail!("selected image identity changed while reading");
        }
        let format = image::ImageFormat::from_path(&candidate.path)
            .context("Selected image format is unavailable")?;
        let img = image::load_from_memory_with_format(&bytes, format)
            .context("Cannot decode selected image")?;

        let (width, height) = img.dimensions();

        // dHash: resize to 9×8 grayscale, compare adjacent pixels
        let gray = img.resize_exact(9, 8, FilterType::Lanczos3).to_luma8();

        let mut hash: u64 = 0;
        for y in 0..8u32 {
            for x in 0..8u32 {
                let left = gray.get_pixel(x, y)[0];
                let right = gray.get_pixel(x + 1, y)[0];
                if left > right {
                    hash |= 1 << (y * 8 + x);
                }
            }
        }

        Ok(HashedImage {
            path: candidate.path.clone(),
            size: meta.len(),
            width,
            height,
            hash,
            identity: candidate.identity.clone(),
            content_digest: digest.finalize().into(),
        })
    }

    #[cfg(test)]
    fn compute_hash(&self, path: &Path) -> Result<HashedImage> {
        let root = path.parent().context("test image parent")?;
        let candidate = SimilarImageCandidate::capture(path.to_path_buf(), root)?;
        self.compute_hash_controlled(&candidate, &AtomicBool::new(false))
    }

    // ── Grouping ────────────────────────────────────────────────────

    fn group_similar(&self, images: &[HashedImage]) -> Vec<SimilarImageGroup> {
        // Filter out solid-color images (hash == 0 or hash == u64::MAX) which produce
        // false positives — all white, black, or uniform-color images share the same dHash.
        let images: Vec<&HashedImage> = images
            .iter()
            .filter(|img| img.hash != 0 && img.hash != u64::MAX)
            .collect();

        let n = images.len();
        if n == 0 {
            return Vec::new();
        }

        // Union-Find for grouping
        let mut parent: Vec<usize> = (0..n).collect();

        // Multi-index hashing via the pigeonhole principle:
        // If Hamming distance ≤ threshold, then among (threshold + 1) equal-width
        // blocks of the 64-bit hash, at least one block must be identical.
        // We bucket by each block and only compare within same-bucket pairs,
        // reducing from O(n²) to O(n * avg_bucket_size * num_blocks).
        let num_blocks = (self.config.threshold + 1) as usize;
        let block_width = 64 / num_blocks; // bits per block

        let threshold = self.config.threshold;

        for block_idx in 0..num_blocks {
            let shift = block_idx * block_width;
            let mask: u64 = if block_idx == num_blocks - 1 {
                // Last block gets all remaining bits
                u64::MAX >> shift
            } else {
                ((1u64 << block_width) - 1) << shift
            };

            // Bucket images by this block's value
            let mut buckets: HashMap<u64, Vec<usize>> = HashMap::new();
            for (i, img) in images.iter().enumerate() {
                let key = (img.hash & mask) >> shift;
                buckets.entry(key).or_default().push(i);
            }

            // Compare only within each bucket
            for indices in buckets.values() {
                for (a_pos, &i) in indices.iter().enumerate() {
                    for &j in &indices[a_pos + 1..] {
                        let dist = hamming_distance(images[i].hash, images[j].hash);
                        if dist <= threshold {
                            union(&mut parent, i, j);
                        }
                    }
                }
            }
        }

        // Collect groups
        let mut groups_map: HashMap<usize, Vec<usize>> = HashMap::new();
        for i in 0..n {
            let root = find(&mut parent, i);
            groups_map.entry(root).or_default().push(i);
        }

        // Build result groups (only those with ≥2 images)
        let mut groups: Vec<SimilarImageGroup> = groups_map
            .into_values()
            .filter(|members| members.len() >= 2)
            .map(|members| {
                let mut infos: Vec<SimilarImageInfo> = members
                    .iter()
                    .map(|&idx| {
                        let img = &images[idx];
                        SimilarImageInfo {
                            path: img.path.clone(),
                            size: img.size,
                            width: img.width,
                            height: img.height,
                            phash: format!("{:016x}", img.hash),
                            identity: Some(img.identity.clone()),
                            content_digest: Some(img.content_digest),
                        }
                    })
                    .collect();

                // Prefer pixel count, then bytes, with a deterministic final tie.
                // These are recommendation heuristics, not proof of original/quality.
                infos.sort_by(|a, b| {
                    let pixels_a = (a.width as u64) * (a.height as u64);
                    let pixels_b = (b.width as u64) * (b.height as u64);
                    pixels_b
                        .cmp(&pixels_a)
                        .then_with(|| b.size.cmp(&a.size))
                        .then_with(|| a.path.cmp(&b.path))
                });

                let total_size: u64 = infos.iter().map(|i| i.size).sum();
                let best_size = infos.first().map_or(0, |i| i.size);
                let recoverable_size = total_size - best_size;

                SimilarImageGroup {
                    images: infos,
                    total_size,
                    recoverable_size,
                }
            })
            .collect();

        // Sort groups by recoverable size (largest first)
        groups.sort_by_key(|b| std::cmp::Reverse(b.recoverable_size));
        groups
    }
}

#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum CollectionStage {
    BeforeMetadata,
    BeforeCanonicalize,
}

#[derive(Default)]
struct ImageCollection {
    candidates: Vec<SimilarImageCandidate>,
    total_files_unverified: usize,
    issues: Vec<SimilarImageIssue>,
    file_limit_reached: bool,
}

impl ImageCollection {
    fn record_issue(&mut self, path: &Path, error: anyhow::Error) {
        self.total_files_unverified += 1;
        if self.issues.len() < 100 {
            self.issues.push(SimilarImageIssue {
                display_name: similar_image_display_name(path),
                reason: similar_image_failure_reason(&error),
            });
        }
    }
}

// ── Helpers ─────────────────────────────────────────────────────────

/// Internal representation while hashing
struct HashedImage {
    path: PathBuf,
    size: u64,
    width: u32,
    height: u32,
    hash: u64,
    identity: FileIdentity,
    content_digest: [u8; 32],
}

struct SimilarImageCandidate {
    path: PathBuf,
    identity: FileIdentity,
    canonical_root: PathBuf,
    root_identity: FileIdentity,
}

impl SimilarImageCandidate {
    #[cfg(test)]
    fn capture(path: PathBuf, root: &Path) -> Result<Self> {
        let root_metadata = std::fs::symlink_metadata(root).context("Cannot stat image root")?;
        if root_metadata.file_type().is_symlink() || !root_metadata.is_dir() {
            anyhow::bail!("image root is not a direct directory");
        }
        let canonical_root = root.canonicalize().context("Cannot resolve image root")?;
        let canonical_path = path
            .canonicalize()
            .context("Cannot resolve selected image")?;
        if !canonical_path.starts_with(&canonical_root) {
            anyhow::bail!("selected image escaped its root");
        }
        let metadata = std::fs::symlink_metadata(&path).context("Cannot stat selected image")?;
        let identity = FileIdentity::from_metadata(&metadata);
        if !identity.is_file() {
            anyhow::bail!("selected image is not a regular file");
        }
        Ok(Self {
            path: canonical_path,
            identity,
            canonical_root,
            root_identity: FileIdentity::from_metadata(&root_metadata),
        })
    }
}

fn open_verified_candidate(candidate: &SimilarImageCandidate) -> Result<File> {
    #[cfg(unix)]
    let file = {
        use std::ffi::CString;
        use std::os::fd::{AsRawFd, FromRawFd};
        use std::os::unix::ffi::OsStrExt;
        use std::path::Component;

        let root_path = CString::new(candidate.canonical_root.as_os_str().as_bytes())
            .map_err(|_| anyhow::anyhow!("selected image root is invalid"))?;
        let root_fd = unsafe {
            libc::open(
                root_path.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if root_fd < 0 {
            return Err(std::io::Error::last_os_error()).context("Cannot open selected image root");
        }
        let mut current = unsafe { File::from_raw_fd(root_fd) };
        let current_root = FileIdentity::from_metadata(
            &current
                .metadata()
                .context("Cannot stat selected image root")?,
        );
        if !candidate.root_identity.matches_scope_root(&current_root) {
            anyhow::bail!("selected image root identity changed");
        }

        let relative = candidate
            .path
            .strip_prefix(&candidate.canonical_root)
            .context("selected image escaped its root")?;
        let components: Vec<_> = relative.components().collect();
        if components.is_empty() {
            anyhow::bail!("selected image path is empty");
        }
        for (index, component) in components.iter().enumerate() {
            let Component::Normal(name) = component else {
                anyhow::bail!("selected image path contains an invalid component");
            };
            let name = CString::new(name.as_bytes())
                .map_err(|_| anyhow::anyhow!("selected image component is invalid"))?;
            let is_last = index + 1 == components.len();
            let mut flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
            if !is_last {
                flags |= libc::O_DIRECTORY;
            }
            let child_fd = unsafe { libc::openat(current.as_raw_fd(), name.as_ptr(), flags) };
            if child_fd < 0 {
                return Err(std::io::Error::last_os_error())
                    .context("Cannot open selected image component");
            }
            current = unsafe { File::from_raw_fd(child_fd) };
        }
        current
    };
    #[cfg(not(unix))]
    let file = {
        let current_root = FileIdentity::capture(&candidate.canonical_root)
            .context("Cannot revalidate selected image root")?;
        if !candidate.root_identity.matches_scope_root(&current_root) {
            anyhow::bail!("selected image root identity changed");
        }
        let canonical_path = candidate
            .path
            .canonicalize()
            .context("Cannot revalidate selected image path")?;
        if !canonical_path.starts_with(&candidate.canonical_root) {
            anyhow::bail!("selected image escaped its root");
        }
        File::open(&candidate.path).context("Cannot open selected image")?
    };
    if FileIdentity::from_metadata(&file.metadata().context("Cannot stat open image")?)
        != candidate.identity
    {
        anyhow::bail!("selected image identity changed before reading");
    }
    Ok(file)
}

/// Render a bounded JPEG thumbnail from a scanner-issued image snapshot.
/// The candidate is reopened relative to the still-selected root with
/// `O_NOFOLLOW`, then identity and content digest are checked before any
/// decoded pixels cross the FFI boundary. Raw paths remain crate-internal.
pub(crate) fn render_verified_thumbnail(
    path: &Path,
    expected_identity: &FileIdentity,
    canonical_root: &Path,
    expected_root_identity: &FileIdentity,
    expected_digest: [u8; 32],
    max_dimension: u32,
) -> Result<Vec<u8>> {
    const MAX_PREVIEW_SOURCE_BYTES: u64 = 50 * 1024 * 1024;

    let candidate = SimilarImageCandidate {
        path: path.to_path_buf(),
        identity: expected_identity.clone(),
        canonical_root: canonical_root.to_path_buf(),
        root_identity: expected_root_identity.clone(),
    };
    let mut file = open_verified_candidate(&candidate)?;
    let metadata = file.metadata().context("Cannot stat thumbnail source")?;
    if metadata.len() > MAX_PREVIEW_SOURCE_BYTES {
        anyhow::bail!("thumbnail source exceeds the bounded preview limit");
    }

    let mut bytes = Vec::with_capacity(usize::try_from(metadata.len()).unwrap_or(0));
    file.read_to_end(&mut bytes)
        .context("Cannot read thumbnail source")?;
    let after = file
        .metadata()
        .context("Cannot revalidate thumbnail source")?;
    if FileIdentity::from_metadata(&after) != *expected_identity {
        anyhow::bail!("thumbnail source identity changed while reading");
    }
    let actual_digest: [u8; 32] = Sha256::digest(&bytes).into();
    if actual_digest != expected_digest {
        anyhow::bail!("thumbnail source content changed after scan");
    }

    let format =
        image::ImageFormat::from_path(path).context("Thumbnail image format is unavailable")?;
    let image = image::load_from_memory_with_format(&bytes, format)
        .context("Cannot decode thumbnail source")?;
    let thumbnail = image.thumbnail(max_dimension, max_dimension);
    let mut encoded = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, 82)
        .encode_image(&thumbnail)
        .context("Cannot encode thumbnail")?;
    Ok(encoded)
}

fn is_cancelled(cancelled: &AtomicBool) -> bool {
    cancelled.load(Ordering::Relaxed)
}

fn similar_image_failure_reason(error: &anyhow::Error) -> SimilarImageFailureReason {
    if error
        .chain()
        .any(|cause| cause.downcast_ref::<image::ImageError>().is_some())
    {
        return SimilarImageFailureReason::DecodeFailed;
    }

    for cause in error.chain() {
        let Some(io_error) = cause.downcast_ref::<std::io::Error>() else {
            continue;
        };
        if io_error.kind() == std::io::ErrorKind::NotFound {
            return SimilarImageFailureReason::ChangedOrUnavailable;
        }
        #[cfg(unix)]
        if matches!(
            io_error.raw_os_error(),
            Some(libc::ELOOP | libc::ENOTDIR | libc::ESTALE)
        ) {
            return SimilarImageFailureReason::ChangedOrUnavailable;
        }
        return SimilarImageFailureReason::ReadFailed;
    }

    SimilarImageFailureReason::ChangedOrUnavailable
}

pub(crate) fn similar_image_display_name(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("Image")
        .to_owned()
}

fn ensure_not_cancelled(cancelled: &AtomicBool) -> Result<()> {
    if is_cancelled(cancelled) {
        anyhow::bail!("similar image scan cancelled");
    }
    Ok(())
}

fn is_photos_library_component(name: &std::ffi::OsStr) -> bool {
    name.to_string_lossy()
        .to_ascii_lowercase()
        .ends_with(".photoslibrary")
}

/// Hamming distance between two 64-bit hashes
#[inline]
fn hamming_distance(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

/// Check if a path has a recognised image extension
fn is_image_extension(path: &Path) -> bool {
    let ext = match path.extension().and_then(|e| e.to_str()) {
        Some(e) => e.to_ascii_lowercase(),
        None => return false,
    };
    matches!(
        ext.as_str(),
        "jpg" | "jpeg" | "png" | "gif" | "bmp" | "tiff" | "tif" | "webp"
    )
}

/// Union-Find: find with iterative path compression (stack-safe for large sets)
fn find(parent: &mut [usize], i: usize) -> usize {
    let mut root = i;
    while parent[root] != root {
        root = parent[root];
    }
    // Path compression: point all nodes on the path directly to root
    let mut current = i;
    while current != root {
        let next = parent[current];
        parent[current] = root;
        current = next;
    }
    root
}

/// Union-Find: merge two sets
fn union(parent: &mut [usize], a: usize, b: usize) {
    let ra = find(parent, a);
    let rb = find(parent, b);
    if ra != rb {
        parent[ra] = rb;
    }
}

// ── Tests ───────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[cfg(unix)]
    struct RestoredPermissions {
        path: PathBuf,
        original: std::fs::Permissions,
    }

    #[cfg(unix)]
    impl RestoredPermissions {
        fn deny_reads(path: PathBuf) -> Self {
            use std::os::unix::fs::PermissionsExt;

            let original = std::fs::metadata(&path).unwrap().permissions();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
            assert_eq!(
                std::fs::File::open(&path)
                    .expect_err("permission-denial tests require a non-root user")
                    .kind(),
                std::io::ErrorKind::PermissionDenied
            );
            Self { path, original }
        }
    }

    #[cfg(unix)]
    impl Drop for RestoredPermissions {
        fn drop(&mut self) {
            std::fs::set_permissions(&self.path, self.original.clone()).unwrap();
        }
    }

    /// Create a tiny 4×4 solid-color PNG in a temp dir
    fn create_test_image(dir: &Path, name: &str, r: u8, g: u8, b: u8) -> PathBuf {
        let path = dir.join(name);
        let img = image::RgbImage::from_fn(4, 4, |_, _| image::Rgb([r, g, b]));
        img.save(&path).expect("save test image");
        path
    }

    /// Create a 10×10 checkerboard image with a non-zero dHash (not solid-color).
    fn create_gradient_image(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        // Checkerboard: alternating bright/dark pixels ensure non-zero dHash
        let img = image::RgbImage::from_fn(10, 10, |x, y| {
            if (x + y) % 2 == 0 {
                image::Rgb([200, 200, 200])
            } else {
                image::Rgb([50, 50, 50])
            }
        });
        img.save(&path).expect("save checkerboard image");
        path
    }

    fn partial_result_scanner() -> SimilarImageScanner {
        SimilarImageScanner::new(SimilarImageConfig {
            threshold: 0,
            min_size: 0,
            max_size: 100 * 1024 * 1024,
            max_files: 1000,
        })
    }

    fn similar_image_limit_scanner(max_files: usize) -> SimilarImageScanner {
        SimilarImageScanner::new(SimilarImageConfig {
            threshold: 0,
            min_size: 0,
            max_size: 100 * 1024 * 1024,
            max_files,
        })
    }

    /// An empty file named .jpg is not an image: it neither uses up the file limit nor counts
    /// as a failed image. A folder with many of them hid the real photos behind the limit.
    #[test]
    fn similar_image_collection_skips_empty_files_before_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        for index in 0..10 {
            std::fs::File::create(dir.path().join(format!("empty {index}.jpg"))).unwrap();
        }
        create_gradient_image(dir.path(), "keeper.png");
        create_gradient_image(dir.path(), "similar.png");

        let result = similar_image_limit_scanner(5)
            .scan(&[dir.path().to_path_buf()])
            .unwrap();

        assert_eq!(result.total_images_scanned, 2);
        assert_eq!(result.total_images_failed, 0);
        assert_eq!(result.total_groups, 1);
        assert!(!result.file_limit_reached);
    }

    /// A folder the walk cannot open (permission denied, as many are in a real ~/Library) is
    /// reported as not checked; the images around it are still compared. It used to fail the
    /// whole scan ("Scan could not be completed").
    #[test]
    #[cfg(unix)]
    fn similar_image_collection_unreadable_folder_is_an_issue_not_a_failed_scan() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        create_gradient_image(dir.path(), "keeper.png");
        create_gradient_image(dir.path(), "similar.png");
        let locked = dir.path().join("Locked");
        std::fs::create_dir(&locked).unwrap();
        create_gradient_image(&locked, "inside.png");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let result = partial_result_scanner().scan(&[dir.path().to_path_buf()]);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();

        let result = result.expect("an unreadable folder must not fail the whole scan");
        assert_eq!(result.total_images_scanned, 2);
        assert_eq!(result.total_groups, 1);
        assert_eq!(result.issues.len(), 1);
        let json = serde_json::to_value(&result).unwrap();
        assert_eq!(json["total_files_unverified"], 1);
    }

    #[test]
    fn similar_image_collection_metadata_failure_preserves_healthy_images_and_reports_issue() {
        let dir = tempfile::tempdir().unwrap();
        create_gradient_image(dir.path(), "keeper.png");
        create_gradient_image(dir.path(), "similar.png");
        let unavailable = create_gradient_image(dir.path(), "unavailable.png");
        let moved = dir.path().join("unavailable.bin");
        let target = unavailable.clone();
        let moved_by_hook = moved.clone();
        let mut scanner = partial_result_scanner();
        scanner.collection_observer = Some(Arc::new(move |stage, path| {
            if stage == CollectionStage::BeforeMetadata && path == target {
                std::fs::rename(path, &moved_by_hook).unwrap();
            }
        }));

        let result = scanner.scan(&[dir.path().to_path_buf()]).unwrap();
        let json = serde_json::to_value(&result).unwrap();

        assert_eq!(json["total_files_unverified"], 1);
        assert_eq!(result.total_images_scanned, 2);
        assert_eq!(result.total_images_failed, 0);
        assert_eq!(result.issues.len(), 1);
        assert_eq!(result.issues[0].display_name, "unavailable.png");
        assert_eq!(
            result.issues[0].reason,
            SimilarImageFailureReason::ChangedOrUnavailable
        );
        assert_eq!(result.total_groups, 1);
        assert!(moved.exists());
        assert!(result
            .groups
            .iter()
            .flat_map(|group| &group.images)
            .all(
                |image| image.path.file_name().and_then(|name| name.to_str())
                    != Some("unavailable.png")
            ));
    }

    #[test]
    fn similar_image_collection_canonicalize_failure_preserves_healthy_images_and_reports_issue() {
        let dir = tempfile::tempdir().unwrap();
        create_gradient_image(dir.path(), "keeper.png");
        create_gradient_image(dir.path(), "similar.png");
        let unavailable = create_gradient_image(dir.path(), "unavailable.png");
        let moved = dir.path().join("unavailable.bin");
        let target = unavailable.clone();
        let moved_by_hook = moved.clone();
        let mut scanner = partial_result_scanner();
        scanner.collection_observer = Some(Arc::new(move |stage, path| {
            if stage == CollectionStage::BeforeCanonicalize && path == target {
                std::fs::rename(path, &moved_by_hook).unwrap();
            }
        }));

        let result = scanner.scan(&[dir.path().to_path_buf()]).unwrap();

        assert_eq!(result.total_files_unverified, 1);
        assert_eq!(result.total_images_scanned, 2);
        assert_eq!(result.total_images_failed, 0);
        assert_eq!(result.issues.len(), 1);
        assert_eq!(result.issues[0].display_name, "unavailable.png");
        assert_eq!(
            result.issues[0].reason,
            SimilarImageFailureReason::ChangedOrUnavailable
        );
        assert_eq!(result.total_groups, 1);
        assert!(moved.exists());
    }

    #[test]
    fn similar_image_collection_and_content_failures_share_partial_result() {
        let dir = tempfile::tempdir().unwrap();
        create_gradient_image(dir.path(), "keeper.png");
        create_gradient_image(dir.path(), "similar.png");
        std::fs::write(dir.path().join("malformed.png"), b"not a png").unwrap();
        let unavailable = create_gradient_image(dir.path(), "unavailable.png");
        let moved = dir.path().join("unavailable.bin");
        let target = unavailable.clone();
        let moved_by_hook = moved.clone();
        let mut scanner = partial_result_scanner();
        scanner.collection_observer = Some(Arc::new(move |stage, path| {
            if stage == CollectionStage::BeforeCanonicalize && path == target {
                std::fs::rename(path, &moved_by_hook).unwrap();
            }
        }));

        let result = scanner.scan(&[dir.path().to_path_buf()]).unwrap();

        assert_eq!(result.total_files_unverified, 1);
        assert_eq!(result.total_images_scanned, 2);
        assert_eq!(result.total_images_failed, 1);
        assert_eq!(result.total_groups, 1);
        assert_eq!(result.issues.len(), 2);
        assert!(result.issues.iter().any(|issue| {
            issue.display_name == "unavailable.png"
                && issue.reason == SimilarImageFailureReason::ChangedOrUnavailable
        }));
        assert!(result.issues.iter().any(|issue| {
            issue.display_name == "malformed.png"
                && issue.reason == SimilarImageFailureReason::DecodeFailed
        }));
        assert!(moved.exists());
    }

    #[test]
    fn similar_image_collection_all_unverified_retains_counts_and_issues() {
        let dir = tempfile::tempdir().unwrap();
        create_gradient_image(dir.path(), "metadata.png");
        create_gradient_image(dir.path(), "canonical.png");
        let mut scanner = partial_result_scanner();
        scanner.collection_observer = Some(Arc::new(move |stage, path| {
            let target_stage = match path.file_name().and_then(|name| name.to_str()) {
                Some("metadata.png") => CollectionStage::BeforeMetadata,
                Some("canonical.png") => CollectionStage::BeforeCanonicalize,
                _ => return,
            };
            if stage == target_stage {
                std::fs::rename(path, path.with_extension("bin")).unwrap();
            }
        }));

        let result = scanner.scan(&[dir.path().to_path_buf()]).unwrap();

        assert_eq!(result.total_files_unverified, 2);
        assert_eq!(result.total_images_scanned, 0);
        assert_eq!(result.total_images_failed, 0);
        assert_eq!(result.issues.len(), 2);
        assert!(result.groups.is_empty());
        assert!(result
            .issues
            .iter()
            .all(|issue| issue.reason == SimilarImageFailureReason::ChangedOrUnavailable));
    }

    #[cfg(unix)]
    #[test]
    fn similar_image_collection_normal_exclusions_are_not_issues() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("notes.txt"), b"not an image").unwrap();
        create_test_image(dir.path(), "too-small.png", 10, 20, 30);
        let photos_library = dir.path().join("Archive.photoslibrary");
        std::fs::create_dir(&photos_library).unwrap();
        create_gradient_image(&photos_library, "hidden.png");
        let outside = tempfile::tempdir().unwrap();
        let outside_image = create_gradient_image(outside.path(), "outside.png");
        symlink(outside_image, dir.path().join("alias.png")).unwrap();

        let result = SimilarImageScanner::new(SimilarImageConfig {
            threshold: 0,
            min_size: 1024,
            max_size: 100 * 1024 * 1024,
            max_files: 1000,
        })
        .scan(&[dir.path().to_path_buf()])
        .unwrap();

        assert_eq!(result.total_files_unverified, 0);
        assert_eq!(result.total_images_scanned, 0);
        assert_eq!(result.total_images_failed, 0);
        assert!(result.issues.is_empty());
    }

    #[test]
    fn consent_guarded_places_are_never_opened() {
        let dir = tempfile::tempdir().unwrap();
        let locked = crate::scanner::consent_guarded::LockedGuardedFolders::create(dir.path());

        let result = SimilarImageScanner::new(SimilarImageConfig {
            threshold: 0,
            min_size: 1024,
            max_size: 100 * 1024 * 1024,
            max_files: 1000,
        })
        .scan(&[dir.path().to_path_buf()])
        .unwrap();

        assert!(
            result.issues.is_empty(),
            "a locked guarded folder was opened: {:?}",
            result.issues
        );
        assert_eq!(result.total_images_failed, 0);
        locked.assert_walk_never_opened(dir.path());
    }

    #[test]
    fn similar_image_collection_issue_overflow_keeps_exact_count_and_one_hundred_details() {
        let dir = tempfile::tempdir().unwrap();
        for index in 0..101 {
            create_gradient_image(dir.path(), &format!("unavailable-{index:03}.png"));
        }
        let mut scanner = partial_result_scanner();
        scanner.collection_observer = Some(Arc::new(move |stage, path| {
            if stage == CollectionStage::BeforeMetadata {
                std::fs::rename(path, path.with_extension("bin")).unwrap();
            }
        }));

        let result = scanner.scan(&[dir.path().to_path_buf()]).unwrap();

        assert_eq!(result.total_files_unverified, 101);
        assert_eq!(result.total_images_scanned, 0);
        assert_eq!(result.total_images_failed, 0);
        assert_eq!(result.issues.len(), 100);
    }

    #[test]
    fn similar_image_collection_and_read_failures_share_one_hundred_issue_cap() {
        let dir = tempfile::tempdir().unwrap();
        for index in 0..100 {
            create_gradient_image(dir.path(), &format!("unavailable-{index:03}.png"));
        }
        std::fs::write(dir.path().join("malformed.png"), b"not a png").unwrap();
        let mut scanner = partial_result_scanner();
        scanner.collection_observer = Some(Arc::new(move |stage, path| {
            if stage == CollectionStage::BeforeMetadata
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("unavailable-"))
            {
                std::fs::rename(path, path.with_extension("bin")).unwrap();
            }
        }));

        let result = scanner.scan(&[dir.path().to_path_buf()]).unwrap();

        assert_eq!(result.total_files_unverified, 100);
        assert_eq!(result.total_images_scanned, 0);
        assert_eq!(result.total_images_failed, 1);
        assert_eq!(result.issues.len(), 100);
        assert!(!result
            .issues
            .iter()
            .any(|issue| issue.display_name == "malformed.png"));
    }

    #[test]
    fn similar_image_collection_unverified_does_not_consume_limit_budget() {
        for (extra_eligible, expected_reached) in [(false, false), (true, true)] {
            let valid = tempfile::tempdir().unwrap();
            create_gradient_image(valid.path(), "keeper.png");
            create_gradient_image(valid.path(), "similar.png");
            let extra = tempfile::tempdir().unwrap();
            if extra_eligible {
                create_gradient_image(extra.path(), "extra.png");
            }
            let unverified = tempfile::tempdir().unwrap();
            let unavailable = create_gradient_image(unverified.path(), "unavailable.png");
            let target = unavailable.clone();
            let mut scanner = similar_image_limit_scanner(2);
            scanner.collection_observer = Some(Arc::new(move |stage, path| {
                if stage == CollectionStage::BeforeMetadata && path == target {
                    std::fs::rename(path, path.with_extension("bin")).unwrap();
                }
            }));

            let result = scanner
                .scan(&[
                    valid.path().to_path_buf(),
                    unverified.path().to_path_buf(),
                    extra.path().to_path_buf(),
                ])
                .unwrap();

            assert_eq!(result.total_images_scanned, 2);
            assert_eq!(result.total_images_failed, 0);
            assert_eq!(result.total_files_unverified, 1);
            assert_eq!(result.file_limit, 2);
            assert_eq!(result.file_limit_reached, expected_reached);
            assert_eq!(result.issues.len(), 1);
        }
    }

    #[test]
    fn similar_image_collection_limit_stops_before_late_fault_hook() {
        let valid = tempfile::tempdir().unwrap();
        create_gradient_image(valid.path(), "keeper.png");
        create_gradient_image(valid.path(), "similar.png");
        let extra = tempfile::tempdir().unwrap();
        create_gradient_image(extra.path(), "extra.png");
        let late = tempfile::tempdir().unwrap();
        let late_image = create_gradient_image(late.path(), "late.png");
        let late_target = late_image.clone();
        let late_hook_invoked = Arc::new(AtomicBool::new(false));
        let observed = Arc::clone(&late_hook_invoked);
        let mut scanner = similar_image_limit_scanner(2);
        scanner.collection_observer = Some(Arc::new(move |stage, path| {
            if stage == CollectionStage::BeforeMetadata && path == late_target {
                observed.store(true, Ordering::Relaxed);
                std::fs::rename(path, path.with_extension("bin")).unwrap();
            }
        }));

        let result = scanner
            .scan(&[
                valid.path().to_path_buf(),
                extra.path().to_path_buf(),
                late.path().to_path_buf(),
            ])
            .unwrap();

        assert_eq!(result.total_images_scanned, 2);
        assert_eq!(result.total_images_failed, 0);
        assert_eq!(result.total_files_unverified, 0);
        assert!(result.file_limit_reached);
        assert!(!late_hook_invoked.load(Ordering::Relaxed));
        assert!(late_image.exists());
        assert!(!late.path().join("late.bin").exists());
    }

    #[test]
    fn similar_image_collection_cancellation_after_hook_still_cancels_scan() {
        let dir = tempfile::tempdir().unwrap();
        let unavailable = create_gradient_image(dir.path(), "unavailable.png");
        let target = unavailable.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let cancelled_by_hook = Arc::clone(&cancelled);
        let mut scanner = partial_result_scanner();
        scanner.collection_observer = Some(Arc::new(move |stage, path| {
            if stage == CollectionStage::BeforeMetadata && path == target {
                std::fs::rename(path, path.with_extension("bin")).unwrap();
                cancelled_by_hook.store(true, Ordering::Relaxed);
            }
        }));

        let result = scanner.scan_controlled(&[dir.path().to_path_buf()], cancelled.as_ref());

        assert!(result.is_err());
        assert!(cancelled.load(Ordering::Relaxed));
    }

    #[test]
    fn similar_image_limit_reports_empty_under_exact_and_exceeded_boundaries() {
        for (image_count, expected_scanned, expected_reached) in
            [(0, 0, false), (1, 1, false), (2, 2, false), (3, 2, true)]
        {
            let dir = tempfile::tempdir().unwrap();
            for index in 0..image_count {
                create_test_image(
                    dir.path(),
                    &format!("image-{index}.png"),
                    index as u8,
                    20,
                    40,
                );
            }

            let result = similar_image_limit_scanner(2)
                .scan(&[dir.path().to_path_buf()])
                .unwrap();
            let json = serde_json::to_value(result).unwrap();

            assert_eq!(json["total_images_scanned"], expected_scanned);
            assert_eq!(json["file_limit"], 2);
            assert_eq!(json["file_limit_reached"], expected_reached);
        }
    }

    #[test]
    fn similar_image_limit_rejects_zero_before_empty_success() {
        let dir = tempfile::tempdir().unwrap();

        let result = similar_image_limit_scanner(0).scan(&[dir.path().to_path_buf()]);

        assert!(result.is_err());
    }

    #[test]
    fn similar_image_limit_exact_cap_ignores_ineligible_following_entries() {
        let eligible = tempfile::tempdir().unwrap();
        create_test_image(eligible.path(), "first.png", 10, 20, 30);
        create_test_image(eligible.path(), "second.png", 40, 50, 60);

        let excluded = tempfile::tempdir().unwrap();
        std::fs::write(excluded.path().join("notes.txt"), b"not an image").unwrap();
        std::fs::create_dir(excluded.path().join("ordinary-directory")).unwrap();
        let photos_library = excluded.path().join("Archive.photoslibrary");
        std::fs::create_dir(&photos_library).unwrap();
        create_test_image(&photos_library, "hidden.png", 70, 80, 90);
        std::fs::write(excluded.path().join("oversized.png"), vec![0_u8; 1025]).unwrap();

        let result = SimilarImageScanner::new(SimilarImageConfig {
            threshold: 0,
            min_size: 0,
            max_size: 1024,
            max_files: 2,
        })
        .scan(&[eligible.path().to_path_buf(), excluded.path().to_path_buf()])
        .unwrap();
        let json = serde_json::to_value(result).unwrap();

        assert_eq!(json["total_images_scanned"], 2);
        assert_eq!(json["file_limit"], 2);
        assert_eq!(json["file_limit_reached"], false);
    }

    #[test]
    fn similar_image_limit_marks_eligible_malformed_extra_without_decoding_it() {
        let eligible = tempfile::tempdir().unwrap();
        create_test_image(eligible.path(), "first.png", 10, 20, 30);
        create_test_image(eligible.path(), "second.png", 40, 50, 60);
        let extra = tempfile::tempdir().unwrap();
        let malformed = b"not a png";
        std::fs::write(extra.path().join("malformed.png"), malformed).unwrap();

        let result = similar_image_limit_scanner(2)
            .scan(&[eligible.path().to_path_buf(), extra.path().to_path_buf()])
            .unwrap();
        let json = serde_json::to_value(result).unwrap();

        assert_eq!(json["total_images_scanned"], 2);
        assert_eq!(json["total_images_failed"], 0);
        assert_eq!(json["file_limit"], 2);
        assert_eq!(json["file_limit_reached"], true);
        assert_eq!(
            std::fs::read(extra.path().join("malformed.png")).unwrap(),
            malformed
        );
    }

    #[cfg(unix)]
    #[test]
    fn similar_image_partial_result_keeps_healthy_group_when_candidate_is_unreadable() {
        let dir = tempfile::tempdir().unwrap();
        create_gradient_image(dir.path(), "keeper.png");
        create_gradient_image(dir.path(), "similar.png");
        let unreadable = create_gradient_image(dir.path(), "bad.png");
        let original = std::fs::read(&unreadable).unwrap();
        let denied = RestoredPermissions::deny_reads(unreadable.clone());

        let result = partial_result_scanner()
            .scan(&[dir.path().to_path_buf()])
            .unwrap();
        let value = serde_json::to_value(&result).unwrap();

        assert_eq!(result.total_images_scanned, 2);
        assert_eq!(result.total_groups, 1);
        assert_eq!(result.total_similar_images, 2);
        assert_eq!(value["total_images_failed"], 1);
        assert_eq!(value["issues"][0]["display_name"], "bad.png");
        assert_eq!(
            result.issues[0].reason,
            SimilarImageFailureReason::ReadFailed
        );

        drop(denied);
        let recovered = partial_result_scanner()
            .scan(&[dir.path().to_path_buf()])
            .unwrap();
        let recovered_value = serde_json::to_value(recovered).unwrap();
        assert_eq!(recovered_value["total_images_failed"], 0);
        assert_eq!(std::fs::read(unreadable).unwrap(), original);
    }

    #[test]
    fn similar_image_partial_result_reports_decode_failure_without_losing_healthy_group() {
        let dir = tempfile::tempdir().unwrap();
        create_gradient_image(dir.path(), "keeper.png");
        create_gradient_image(dir.path(), "similar.png");
        std::fs::write(dir.path().join("malformed.png"), b"not a png").unwrap();

        let result = partial_result_scanner()
            .scan(&[dir.path().to_path_buf()])
            .unwrap();
        let value = serde_json::to_value(&result).unwrap();

        assert_eq!(result.total_images_scanned, 2);
        assert_eq!(result.total_groups, 1);
        assert_eq!(value["total_images_failed"], 1);
        assert_eq!(value["issues"][0]["display_name"], "malformed.png");
        assert_eq!(
            result.issues[0].reason,
            SimilarImageFailureReason::DecodeFailed
        );
    }

    #[test]
    fn similar_image_partial_result_distinguishes_all_failed_from_empty() {
        let malformed = tempfile::tempdir().unwrap();
        std::fs::write(malformed.path().join("bad.png"), b"not a png").unwrap();
        let failed = partial_result_scanner()
            .scan(&[malformed.path().to_path_buf()])
            .unwrap();
        let failed_value = serde_json::to_value(&failed).unwrap();
        assert_eq!(failed.total_images_scanned, 0);
        assert_eq!(failed_value["total_images_failed"], 1);

        let empty = tempfile::tempdir().unwrap();
        let empty_result = partial_result_scanner()
            .scan(&[empty.path().to_path_buf()])
            .unwrap();
        let empty_value = serde_json::to_value(empty_result).unwrap();
        assert_eq!(empty_value["total_images_failed"], 0);
    }

    /// Build a deterministic, licence-free mini corpus. Each family has a
    /// distinct horizontal structure (what dHash measures); the exposed
    /// variant preserves that structure while changing every pixel value.
    fn create_labeled_corpus_image(dir: &Path, family: u8, exposed_variant: bool) -> PathBuf {
        let suffix = if exposed_variant {
            "exposed"
        } else {
            "original"
        };
        let path = dir.join(format!("family-{family}-{suffix}.png"));
        let img = image::RgbImage::from_fn(72, 64, |x, y| {
            let cell_x = x / 8;
            let cell_y = y / 8;
            let raw = match family {
                0 => ((cell_x % 2) * 150 + (cell_y % 2) * 20 + 30) as u8,
                1 => (((cell_x + cell_y) % 3) * 70 + 30) as u8,
                2 => (((cell_x ^ cell_y) % 4) * 55 + 25) as u8,
                _ => (((cell_x * 5 + cell_y * 3 + cell_x * cell_y) % 5) * 45 + 25) as u8,
            };
            let value = if exposed_variant {
                ((u16::from(raw) * 3 / 4) + 24) as u8
            } else {
                raw
            };
            image::Rgb([value, value, value])
        });
        img.save(&path).expect("save labeled corpus image");
        path
    }

    #[test]
    fn test_hamming_distance_identical() {
        assert_eq!(hamming_distance(0, 0), 0);
        assert_eq!(hamming_distance(u64::MAX, u64::MAX), 0);
    }

    #[test]
    fn test_hamming_distance_one_bit() {
        assert_eq!(hamming_distance(0, 1), 1);
        assert_eq!(hamming_distance(0b1111, 0b1110), 1);
    }

    #[test]
    fn test_hamming_distance_max() {
        assert_eq!(hamming_distance(0, u64::MAX), 64);
    }

    #[test]
    fn test_is_image_extension() {
        assert!(is_image_extension(Path::new("photo.jpg")));
        assert!(is_image_extension(Path::new("photo.JPEG")));
        assert!(is_image_extension(Path::new("photo.png")));
        assert!(is_image_extension(Path::new("photo.gif")));
        assert!(is_image_extension(Path::new("photo.webp")));
        assert!(is_image_extension(Path::new("photo.bmp")));
        assert!(is_image_extension(Path::new("photo.tiff")));
        assert!(is_image_extension(Path::new("photo.tif")));
        assert!(!is_image_extension(Path::new("photo.txt")));
        assert!(!is_image_extension(Path::new("photo.mp4")));
        assert!(!is_image_extension(Path::new("noext")));
    }

    #[test]
    fn test_compute_hash_solid_color() {
        let dir = tempfile::tempdir().unwrap();
        let path = create_test_image(dir.path(), "red.png", 255, 0, 0);

        let scanner = SimilarImageScanner::default();
        let result = scanner.compute_hash(&path);
        assert!(result.is_ok());
        let hashed = result.unwrap();
        assert_eq!(hashed.width, 4);
        assert_eq!(hashed.height, 4);
    }

    #[test]
    fn controlled_scan_cancels_between_image_read_chunks() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("large.png"), vec![0x5a; 1024 * 1024]).unwrap();
        let cancelled = Arc::new(AtomicBool::new(false));
        let observed = Arc::clone(&cancelled);
        let mut scanner = SimilarImageScanner::new(SimilarImageConfig {
            min_size: 0,
            ..SimilarImageConfig::default()
        });
        scanner.read_chunk_observer = Some(Arc::new(move |chunk| {
            if chunk == 1 {
                observed.store(true, Ordering::Relaxed);
            }
        }));

        let result =
            scanner.scan_controlled(&[dir.path().canonicalize().unwrap()], cancelled.as_ref());

        assert!(result.is_err());
        assert!(cancelled.load(Ordering::Relaxed));
    }

    #[cfg(unix)]
    #[test]
    fn controlled_scan_rejects_file_replaced_by_symlink_after_collection() {
        use std::os::unix::fs::symlink;

        let selected = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let pattern = image::RgbImage::from_fn(32, 32, |x, y| {
            let bright = if (x / 3) % 2 == 0 { 200_u32 } else { 40_u32 };
            let shade = ((bright + (y * 3) % 40).min(255)) as u8;
            image::Rgb([shade, shade, shade])
        });
        let selected_a = selected.path().join("a.png");
        let selected_b = selected.path().join("b.png");
        let original_a = selected.path().join("original-a.png");
        let outside_a = outside.path().join("outside.png");
        pattern.save(&selected_a).unwrap();
        pattern.save(&selected_b).unwrap();
        pattern.save(&outside_a).unwrap();
        let replace_from = selected_a.clone();
        let replace_to = original_a.clone();
        let link_target = outside_a.clone();
        let mut scanner = SimilarImageScanner::new(SimilarImageConfig {
            threshold: 0,
            min_size: 0,
            ..SimilarImageConfig::default()
        });
        scanner.post_collect_observer = Some(Arc::new(move || {
            std::fs::rename(&replace_from, &replace_to).unwrap();
            symlink(&link_target, &replace_from).unwrap();
        }));

        let result = scanner
            .scan_controlled(
                &[selected.path().canonicalize().unwrap()],
                &AtomicBool::new(false),
            )
            .unwrap();

        assert_eq!(result.total_images_scanned, 1);
        assert_eq!(result.total_images_failed, 1);
        assert_eq!(result.issues.len(), 1);
        assert_eq!(
            result.issues[0].reason,
            SimilarImageFailureReason::ChangedOrUnavailable
        );
        assert!(result.groups.is_empty());
        assert!(original_a.exists());
        assert!(outside_a.exists());
    }

    #[cfg(unix)]
    #[test]
    fn controlled_scan_rejects_intermediate_symlink_even_when_files_keep_identity() {
        use std::os::unix::fs::symlink;

        let selected = tempfile::tempdir().unwrap();
        let nested = selected.path().join("nested");
        let original = selected.path().join("original-nested");
        std::fs::create_dir(&nested).unwrap();
        let pattern = image::RgbImage::from_fn(32, 32, |x, y| {
            let shade = ((x * 7 + y * 3) % 255) as u8;
            image::Rgb([shade, shade, shade])
        });
        pattern.save(nested.join("a.png")).unwrap();
        pattern.save(nested.join("b.png")).unwrap();
        let move_from = nested.clone();
        let move_to = original.clone();
        let link_target = original.clone();
        let mut scanner = SimilarImageScanner::new(SimilarImageConfig {
            threshold: 0,
            min_size: 0,
            ..SimilarImageConfig::default()
        });
        scanner.post_collect_observer = Some(Arc::new(move || {
            std::fs::rename(&move_from, &move_to).unwrap();
            symlink(&link_target, &move_from).unwrap();
        }));

        let result = scanner
            .scan_controlled(
                &[selected.path().canonicalize().unwrap()],
                &AtomicBool::new(false),
            )
            .unwrap();

        assert_eq!(result.total_images_scanned, 0);
        assert_eq!(result.total_images_failed, 2);
        assert_eq!(result.issues.len(), 2);
        assert!(result
            .issues
            .iter()
            .all(|issue| issue.reason == SimilarImageFailureReason::ChangedOrUnavailable));
        assert!(result.groups.is_empty());
        assert!(original.join("a.png").exists());
        assert!(original.join("b.png").exists());
    }

    #[test]
    fn test_identical_images_grouped() {
        let dir = tempfile::tempdir().unwrap();
        // Use gradient images instead of solid-color to avoid hash==0 filter
        create_gradient_image(dir.path(), "a.png");
        create_gradient_image(dir.path(), "b.png");
        create_gradient_image(dir.path(), "c.png");

        let scanner = SimilarImageScanner::new(SimilarImageConfig {
            threshold: 8,
            min_size: 0,
            max_size: 100 * 1024 * 1024,
            max_files: 1000,
        });

        let result = scanner.scan(&[dir.path().to_path_buf()]).unwrap();
        assert_eq!(result.total_groups, 1);
        assert_eq!(result.groups[0].images.len(), 3);
    }

    #[test]
    fn test_different_images_not_grouped() {
        let dir = tempfile::tempdir().unwrap();
        // Solid black
        create_test_image(dir.path(), "black.png", 0, 0, 0);
        // Solid white
        create_test_image(dir.path(), "white.png", 255, 255, 255);

        let scanner = SimilarImageScanner::new(SimilarImageConfig {
            threshold: 0,
            min_size: 0,
            max_size: 100 * 1024 * 1024,
            max_files: 1000,
        });

        let result = scanner.scan(&[dir.path().to_path_buf()]).unwrap();
        // Solid colors produce zero/max dHash and are intentionally filtered
        // out of grouping to avoid false positives.
        assert_eq!(result.total_groups, 0);
        assert!(result.total_images_scanned == 2);
    }

    #[test]
    fn labeled_transform_corpus_has_full_recall_and_no_cross_family_false_positives() {
        let dir = tempfile::tempdir().unwrap();
        for family in 0..4 {
            create_labeled_corpus_image(dir.path(), family, false);
            create_labeled_corpus_image(dir.path(), family, true);
        }
        let scanner = SimilarImageScanner::new(SimilarImageConfig {
            threshold: 8,
            min_size: 0,
            max_size: 100 * 1024 * 1024,
            max_files: 1000,
        });

        let result = scanner.scan(&[dir.path().to_path_buf()]).unwrap();

        assert_eq!(result.total_images_scanned, 8);
        assert_eq!(
            result.groups.len(),
            4,
            "each labeled family needs one group"
        );
        for group in &result.groups {
            assert_eq!(
                group.images.len(),
                2,
                "cross-family grouping is a false positive"
            );
            let mut families = group.images.iter().map(|image| {
                image
                    .path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .split('-')
                    .nth(1)
                    .unwrap()
                    .to_owned()
            });
            let expected = families.next().unwrap();
            assert!(families.all(|family| family == expected));
        }
        eprintln!("similar-image labeled corpus: recall=4/4 false_positive_groups=0/4");
    }

    #[test]
    fn test_no_images_returns_empty() {
        let dir = tempfile::tempdir().unwrap();
        // Create a non-image file
        let txt = dir.path().join("readme.txt");
        std::fs::File::create(&txt)
            .unwrap()
            .write_all(b"hello")
            .unwrap();

        let scanner = SimilarImageScanner::default();
        let result = scanner.scan(&[dir.path().to_path_buf()]).unwrap();
        assert_eq!(result.total_images_scanned, 0);
        assert_eq!(result.total_images_failed, 0);
        assert_eq!(result.total_groups, 0);
    }

    #[test]
    fn test_min_size_filter() {
        let dir = tempfile::tempdir().unwrap();
        // Create a tiny image that should be below threshold
        create_test_image(dir.path(), "tiny.png", 50, 50, 50);

        let scanner = SimilarImageScanner::new(SimilarImageConfig {
            threshold: 8,
            min_size: 1024 * 1024, // 1 MB — the test image is way smaller
            max_size: 100 * 1024 * 1024,
            max_files: 1000,
        });

        let result = scanner.scan(&[dir.path().to_path_buf()]).unwrap();
        assert_eq!(result.total_images_scanned, 0);
        assert_eq!(result.total_images_failed, 0);
    }

    #[test]
    fn test_config_default() {
        let cfg = SimilarImageConfig::default();
        assert_eq!(cfg.threshold, 8);
        assert_eq!(cfg.min_size, 10 * 1024);
        assert_eq!(cfg.max_size, 50 * 1024 * 1024);
        assert_eq!(cfg.max_files, 50_000);
    }

    #[test]
    fn test_union_find() {
        let mut parent: Vec<usize> = (0..5).collect();
        union(&mut parent, 0, 1);
        union(&mut parent, 2, 3);
        union(&mut parent, 1, 3);
        assert_eq!(find(&mut parent, 0), find(&mut parent, 3));
        assert_ne!(find(&mut parent, 0), find(&mut parent, 4));
    }

    #[test]
    fn test_similar_image_group_sorting() {
        // Groups should be sorted by recoverable_size descending
        let dir = tempfile::tempdir().unwrap();
        create_test_image(dir.path(), "a1.png", 80, 80, 80);
        create_test_image(dir.path(), "a2.png", 80, 80, 80);

        let scanner = SimilarImageScanner::new(SimilarImageConfig {
            threshold: 10,
            min_size: 0,
            max_size: 100 * 1024 * 1024,
            max_files: 1000,
        });

        let result = scanner.scan(&[dir.path().to_path_buf()]).unwrap();
        // Verify groups are sorted by recoverable_size desc
        for w in result.groups.windows(2) {
            assert!(w[0].recoverable_size >= w[1].recoverable_size);
        }
    }

    // Exercise real grouping with independently specified dimensions and hashes;
    // file identity/digest still come from test-owned files, not invented values.
    fn assert_keeper_ranking_for_all_orders(
        entries: [(&str, u64, u32, u32); 3],
        expected_names: [&str; 3],
        expected_total: u64,
        expected_reviewable: u64,
    ) {
        let dir = tempfile::tempdir().unwrap();
        for (index, (name, size, _, _)) in entries.iter().enumerate() {
            std::fs::write(dir.path().join(name), vec![index as u8 + 1; *size as usize]).unwrap();
        }
        let scanner = SimilarImageScanner::default();
        for order in [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ] {
            let inputs: [HashedImage; 3] = order.map(|index| {
                let (name, size, width, height) = entries[index];
                let path = dir.path().join(name);
                HashedImage {
                    identity: FileIdentity::capture(&path).unwrap(),
                    content_digest: Sha256::digest(std::fs::read(&path).unwrap()).into(),
                    path,
                    size,
                    width,
                    height,
                    hash: 0x5a5a5a5a5a5a5a5a,
                }
            });
            let groups = scanner.group_similar(&inputs);
            assert_eq!(groups.len(), 1);
            let group = &groups[0];
            let names: Vec<_> = group
                .images
                .iter()
                .map(|image| image.path.file_name().unwrap().to_str().unwrap())
                .collect();
            assert_eq!(names, expected_names, "input order {order:?}");
            assert_eq!(group.total_size, expected_total);
            assert_eq!(group.recoverable_size, expected_reviewable);
            for image in &group.images {
                let source = inputs
                    .iter()
                    .find(|input| input.path == image.path)
                    .unwrap();
                assert_eq!(image.identity.as_ref(), Some(&source.identity));
                assert_eq!(image.content_digest, Some(source.content_digest));
                assert_eq!(image.phash, "5a5a5a5a5a5a5a5a");
            }
        }
    }

    #[test]
    fn keeper_ranking_prefers_larger_file_when_pixel_counts_match() {
        assert_keeper_ranking_for_all_orders(
            [
                ("a-original.jpg", 50, 600, 400),
                ("m-image.jpg", 110, 600, 400),
                ("z-copy.png", 200, 600, 400),
            ],
            ["z-copy.png", "m-image.jpg", "a-original.jpg"],
            360,
            160,
        );
    }

    #[test]
    fn keeper_ranking_prioritizes_pixels_over_file_size() {
        assert_keeper_ranking_for_all_orders(
            [
                ("a-large-file.png", 900, 320, 240),
                ("m-medium.jpg", 20, 600, 400),
                ("z-high-resolution.jpg", 10, 640, 480),
            ],
            ["z-high-resolution.jpg", "m-medium.jpg", "a-large-file.png"],
            930,
            920,
        );
    }

    #[test]
    fn keeper_ranking_breaks_complete_ties_by_path_not_input_order() {
        assert_keeper_ranking_for_all_orders(
            [
                ("z.png", 100, 600, 400),
                ("m-original.png", 100, 600, 400),
                ("a.jpg", 100, 600, 400),
            ],
            ["a.jpg", "m-original.png", "z.png"],
            300,
            200,
        );
    }

    #[test]
    fn test_similar_images_result_serializable() {
        let result = SimilarImagesResult {
            groups: vec![],
            total_images_scanned: 0,
            total_images_failed: 0,
            total_files_unverified: 0,
            issues: vec![],
            file_limit: 50_000,
            file_limit_reached: false,
            total_groups: 0,
            total_similar_images: 0,
            total_recoverable_size: 0,
            scan_duration_ms: 42,
        };
        let json = serde_json::to_string(&result).unwrap();
        assert!(json.contains("\"scan_duration_ms\":42"));
    }
}
