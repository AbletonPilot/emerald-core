//! Photo Junk Scanner
//!
//! Detects recoverable space in macOS Photos library:
//! - Derivative thumbnails and previews (resources/derivatives/)
//! - Render files (resources/renders/)
//! - Orphaned face-tile caches
//!
//! These files are regenerated automatically by Photos.app when needed.

use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};
use walkdir::WalkDir;

/// A detected photo junk item
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhotoJunkItem {
    pub path: PathBuf,
    pub size: u64,
    pub category: PhotoJunkCategory,
}

/// Categories of photo junk
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PhotoJunkCategory {
    /// Thumbnail and preview derivatives
    Derivatives,
    /// Rendered versions for editing
    Renders,
    /// Face recognition tile caches
    FaceTiles,
    /// Partially downloaded cloud originals
    PartialDownloads,
}

impl PhotoJunkCategory {
    /// Whether this category is derived/rebuildable and therefore eligible for
    /// the permanent Photo Junk policy.
    pub const fn is_safe_auto_clean(self) -> bool {
        matches!(self, Self::Derivatives | Self::Renders | Self::FaceTiles)
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Derivatives => "Photo Thumbnails & Previews",
            Self::Renders => "Photo Render Files",
            Self::FaceTiles => "Face Recognition Cache",
            Self::PartialDownloads => "Partial iCloud Downloads",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            Self::Derivatives => "Cached thumbnails and preview images (auto-regenerated)",
            Self::Renders => "Rendered versions for photo editing (auto-regenerated)",
            Self::FaceTiles => "Face detection tile cache files",
            Self::PartialDownloads => "Incomplete iCloud photo downloads",
        }
    }
}

impl fmt::Display for PhotoJunkCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

/// Result of a photo junk scan
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhotoJunkResult {
    pub items: Vec<PhotoJunkItem>,
    pub total_size: u64,
    pub library_path: Option<PathBuf>,
    pub category_breakdown: Vec<(String, u64, usize)>,
}

/// Scanner for Photos library junk
pub struct PhotoJunkScanner;

impl Default for PhotoJunkScanner {
    fn default() -> Self {
        Self::new()
    }
}

impl PhotoJunkScanner {
    pub fn new() -> Self {
        Self
    }

    /// Find the default Photos library path
    fn find_photos_library() -> Option<PathBuf> {
        let home = crate::home_dir()?;
        let default_path = home.join("Pictures/Photos Library.photoslibrary");
        if default_path.exists() {
            return Some(default_path);
        }

        // Check alternate location
        let alt_path = home.join("Pictures/Photos.photoslibrary");
        if alt_path.exists() {
            return Some(alt_path);
        }

        None
    }

    /// Scan for photo junk files
    pub fn scan(&self) -> Result<PhotoJunkResult> {
        info!("Starting Photo Junk scan");

        let library_path = Self::find_photos_library();

        let library = match &library_path {
            Some(p) => p.clone(),
            None => {
                info!("No Photos library found");
                return Ok(PhotoJunkResult {
                    items: Vec::new(),
                    total_size: 0,
                    library_path: None,
                    category_breakdown: Vec::new(),
                });
            }
        };

        Ok(self.scan_library(library))
    }

    /// Scan a known Photos library while offering only derived/rebuildable
    /// artifacts. Partially downloaded originals are deliberately outside the
    /// result and reclaimable totals.
    fn scan_library(&self, library: PathBuf) -> PhotoJunkResult {
        let mut items = Vec::new();

        // 1. Scan derivatives (thumbnails/previews)
        let derivatives_path = library.join("resources/derivatives");
        self.scan_directory(
            &derivatives_path,
            PhotoJunkCategory::Derivatives,
            &mut items,
        );

        // 2. Scan renders
        let renders_path = library.join("resources/renders");
        self.scan_directory(&renders_path, PhotoJunkCategory::Renders, &mut items);

        // 3. Scan face tile caches
        let faces_path = library.join("resources/cpl/faces");
        self.scan_directory(&faces_path, PhotoJunkCategory::FaceTiles, &mut items);

        // Also check sceneprint/facetile directories
        let facetile_path = library.join("scopes/cloudphotolibrary/resources/derivatives/facetile");
        self.scan_directory(&facetile_path, PhotoJunkCategory::FaceTiles, &mut items);

        let total_size: u64 = items.iter().map(|i| i.size).sum();

        // Build category breakdown
        let category_breakdown = self.build_breakdown(&items);

        info!(
            "Photo Junk scan complete: {} items, {} total",
            items.len(),
            crate::utils::format_bytes(total_size)
        );

        PhotoJunkResult {
            items,
            total_size,
            library_path: Some(library),
            category_breakdown,
        }
    }

    /// Scan a directory for junk files
    fn scan_directory(
        &self,
        path: &Path,
        category: PhotoJunkCategory,
        items: &mut Vec<PhotoJunkItem>,
    ) {
        if !path.exists() {
            debug!("Path does not exist: {:?}", path);
            return;
        }

        for entry in WalkDir::new(path)
            .follow_links(false)
            .min_depth(1)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if entry.file_type().is_file() {
                if let Ok(metadata) = entry.metadata() {
                    items.push(PhotoJunkItem {
                        path: entry.path().to_path_buf(),
                        size: metadata.len(),
                        category,
                    });
                }
            }
        }
    }

    /// Build per-category size/count breakdown
    fn build_breakdown(&self, items: &[PhotoJunkItem]) -> Vec<(String, u64, usize)> {
        use std::collections::HashMap;
        let mut map: HashMap<&str, (u64, usize)> = HashMap::new();

        for item in items {
            let entry = map.entry(item.category.display_name()).or_insert((0, 0));
            entry.0 += item.size;
            entry.1 += 1;
        }

        let mut breakdown: Vec<(String, u64, usize)> = map
            .into_iter()
            .map(|(name, (size, count))| (name.to_string(), size, count))
            .collect();
        breakdown.sort_by_key(|b| std::cmp::Reverse(b.1));
        breakdown
    }

    /// Clean photo junk files
    pub fn clean(&self, items: &[PhotoJunkItem], dry_run: bool) -> Result<u64> {
        let mut freed = 0u64;
        let cleaner = crate::cleaner::Cleaner::new();

        for item in items {
            if !item.category.is_safe_auto_clean() {
                debug!("Skipping original photo data: {:?}", item.path);
                continue;
            }
            if dry_run {
                info!(
                    "[DRY RUN] Would delete: {:?} ({})",
                    item.path,
                    crate::utils::format_bytes(item.size)
                );
                freed += item.size;
            } else {
                let mode =
                    crate::cleaner::deletion_policy(crate::cleaner::CleanupFeature::PhotoJunk)
                        .default_mode;
                match cleaner.delete_file(&item.path, mode) {
                    Ok(()) => {
                        freed += item.size;
                        debug!("Deleted: {:?}", item.path);
                    }
                    Err(e) => {
                        warn!("Failed to delete {:?}: {}", item.path, e);
                    }
                }
            }
        }

        info!(
            "Photo junk cleanup: freed {}",
            crate::utils::format_bytes(freed)
        );
        Ok(freed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_photo_junk_category_display() {
        assert_eq!(
            PhotoJunkCategory::Derivatives.display_name(),
            "Photo Thumbnails & Previews"
        );
        assert_eq!(
            PhotoJunkCategory::Renders.display_name(),
            "Photo Render Files"
        );
        assert_eq!(
            PhotoJunkCategory::FaceTiles.display_name(),
            "Face Recognition Cache"
        );
        assert_eq!(
            PhotoJunkCategory::PartialDownloads.display_name(),
            "Partial iCloud Downloads"
        );
    }

    #[test]
    fn test_photo_junk_category_description() {
        let categories = [
            PhotoJunkCategory::Derivatives,
            PhotoJunkCategory::Renders,
            PhotoJunkCategory::FaceTiles,
            PhotoJunkCategory::PartialDownloads,
        ];
        for cat in &categories {
            assert!(!cat.description().is_empty());
        }
    }

    #[test]
    fn test_photo_junk_scanner_creation() {
        let scanner = PhotoJunkScanner::new();
        let default = PhotoJunkScanner;
        let _ = scanner;
        let _ = default;
    }

    #[test]
    fn test_photo_junk_scan_runs() {
        let scanner = PhotoJunkScanner::new();
        let result = scanner.scan().unwrap();
        // Result should be valid even if no Photos library exists
        assert!(result.total_size == result.items.iter().map(|i| i.size).sum::<u64>());
    }

    #[test]
    fn test_photo_junk_result_no_library() {
        // If library doesn't exist, should return empty result
        let scanner = PhotoJunkScanner::new();
        let result = scanner.scan().unwrap();
        // Just verify it doesn't crash — library may or may not exist on CI
        let _ = result;
    }

    #[test]
    fn test_photo_junk_clean_dry_run() {
        let items = vec![PhotoJunkItem {
            path: PathBuf::from("/tmp/nonexistent_photo_junk_test.jpg"),
            size: 1024,
            category: PhotoJunkCategory::Derivatives,
        }];
        let scanner = PhotoJunkScanner::new();
        let freed = scanner.clean(&items, true).unwrap();
        assert_eq!(freed, 1024); // dry run counts but doesn't delete
    }

    #[test]
    fn partial_download_original_is_not_reclaimable_even_in_dry_run() {
        let dir = tempfile::TempDir::new().unwrap();
        let partial = dir
            .path()
            .join("resources/cloudsharing/data/original.partial");
        std::fs::create_dir_all(partial.parent().unwrap()).unwrap();
        std::fs::write(&partial, b"original bytes").unwrap();
        let items = vec![PhotoJunkItem {
            path: partial.clone(),
            size: 14,
            category: PhotoJunkCategory::PartialDownloads,
        }];

        let freed = PhotoJunkScanner::new().clean(&items, true).unwrap();

        assert_eq!(
            freed, 0,
            "partially downloaded originals are not reclaimable"
        );
        assert!(
            partial.exists(),
            "cleanup must leave original media untouched"
        );
    }

    #[test]
    fn scan_library_offers_only_derived_photo_artifacts() {
        let library = tempfile::TempDir::new().unwrap();
        let derivative = library.path().join("resources/derivatives/thumb.jpg");
        let partial = library
            .path()
            .join("resources/cloudsharing/data/original.partial");
        std::fs::create_dir_all(derivative.parent().unwrap()).unwrap();
        std::fs::create_dir_all(partial.parent().unwrap()).unwrap();
        std::fs::write(&derivative, b"thumb").unwrap();
        std::fs::write(&partial, b"original bytes").unwrap();

        let result = PhotoJunkScanner::new().scan_library(library.path().to_path_buf());

        assert_eq!(result.items.len(), 1);
        assert_eq!(result.items[0].path, derivative);
        assert_eq!(result.total_size, 5);
        assert!(partial.exists(), "scan is read-only for excluded originals");
    }

    #[test]
    fn test_photo_junk_breakdown() {
        let scanner = PhotoJunkScanner::new();
        let items = vec![
            PhotoJunkItem {
                path: PathBuf::from("/a"),
                size: 100,
                category: PhotoJunkCategory::Derivatives,
            },
            PhotoJunkItem {
                path: PathBuf::from("/b"),
                size: 200,
                category: PhotoJunkCategory::Derivatives,
            },
            PhotoJunkItem {
                path: PathBuf::from("/c"),
                size: 500,
                category: PhotoJunkCategory::Renders,
            },
        ];
        let breakdown = scanner.build_breakdown(&items);
        assert_eq!(breakdown.len(), 2);
        // Renders should come first (largest)
        assert_eq!(breakdown[0].0, "Photo Render Files");
        assert_eq!(breakdown[0].1, 500);
        assert_eq!(breakdown[0].2, 1);
    }

    #[test]
    fn test_photo_junk_serde_roundtrip() {
        let result = PhotoJunkResult {
            items: vec![PhotoJunkItem {
                path: PathBuf::from("/test/photo.jpg"),
                size: 4096,
                category: PhotoJunkCategory::FaceTiles,
            }],
            total_size: 4096,
            library_path: Some(PathBuf::from(
                "/Users/test/Pictures/Photos Library.photoslibrary",
            )),
            category_breakdown: vec![("Face Recognition Cache".into(), 4096, 1)],
        };
        let json = serde_json::to_string(&result).unwrap();
        let deserialized: PhotoJunkResult = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.total_size, 4096);
        assert_eq!(deserialized.items.len(), 1);
    }

    #[test]
    fn test_photo_junk_category_display_trait() {
        assert_eq!(
            format!("{}", PhotoJunkCategory::Derivatives),
            "Photo Thumbnails & Previews"
        );
        assert_eq!(
            format!("{}", PhotoJunkCategory::FaceTiles),
            "Face Recognition Cache"
        );
        assert_eq!(
            format!("{}", PhotoJunkCategory::PartialDownloads),
            "Partial iCloud Downloads"
        );
    }
}
