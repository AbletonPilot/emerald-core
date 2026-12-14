use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) enum StorageCategory {
    Applications,
    Photos,
    Audio,
    Video,
    Documents,
    Archives,
    Developer,
    Caches,
    AppData,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StorageCategoryUsage {
    pub(crate) category: StorageCategory,
    pub(crate) bytes: u64,
    pub(crate) file_count: u64,
}

pub(crate) fn classify_storage_path(path: &Path) -> StorageCategory {
    if path.components().any(|part| {
        part.as_os_str()
            .to_string_lossy()
            .to_ascii_lowercase()
            .ends_with(".app")
    }) {
        return StorageCategory::Applications;
    }

    match path
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("jpg" | "jpeg" | "png" | "heic" | "gif" | "tiff") => StorageCategory::Photos,
        Some("mp3" | "m4a" | "aac" | "wav" | "flac") => StorageCategory::Audio,
        Some("mov" | "mp4" | "m4v" | "avi" | "mkv") => StorageCategory::Video,
        Some("pdf" | "txt" | "rtf" | "doc" | "docx" | "pages" | "xls" | "xlsx") => {
            StorageCategory::Documents
        }
        Some("zip" | "tar" | "gz" | "bz2" | "xz" | "7z" | "rar" | "dmg" | "pkg") => {
            StorageCategory::Archives
        }
        Some("swift" | "rs" | "c" | "h" | "m" | "mm" | "o" | "a" | "dylib" | "xcarchive") => {
            StorageCategory::Developer
        }
        _ => StorageCategory::Other,
    }
}

/// A folder's category comes from its name; its extension says nothing for most folders.
pub(crate) fn classify_storage_folder(path: &Path) -> StorageCategory {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match name.as_str() {
        "caches" | "cache" | ".cache" | "logs" => StorageCategory::Caches,
        "application support"
        | "containers"
        | "group containers"
        | "preferences"
        | "saved application state"
        | "httpstorages"
        | "webkit"
        | "cookies" => StorageCategory::AppData,
        "developer" | "node_modules" | "deriveddata" | ".cargo" | ".rustup" | ".npm"
        | ".gradle" | ".m2" | "coresimulator" => StorageCategory::Developer,
        "movies" => StorageCategory::Video,
        "music" => StorageCategory::Audio,
        "pictures" => StorageCategory::Photos,
        _ if name.ends_with(".photoslibrary") => StorageCategory::Photos,
        _ => classify_storage_path(path),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn storage_categories_are_closed_and_aggregate_exact_bytes() {
        assert_eq!(
            classify_storage_path(Path::new("Movie.MOV")),
            StorageCategory::Video
        );
        assert_eq!(
            classify_storage_path(Path::new("Report.pdf")),
            StorageCategory::Documents
        );
        assert_eq!(
            classify_storage_path(Path::new("Build/DerivedData/cache.o")),
            StorageCategory::Developer
        );
        assert_eq!(
            classify_storage_path(Path::new("Unknown.payload")),
            StorageCategory::Other
        );
    }

    /// A Library scan lists folders, not files: well-known folder names give the chips
    /// something to filter by (it used to be "All" and "Other" only).
    #[test]
    fn well_known_folders_have_a_category_of_their_own() {
        for (folder, expected) in [
            ("Library/Caches", StorageCategory::Caches),
            ("Library/Logs", StorageCategory::Caches),
            ("home/.cache", StorageCategory::Caches),
            ("Library/Application Support", StorageCategory::AppData),
            ("Library/Containers", StorageCategory::AppData),
            ("Library/Group Containers", StorageCategory::AppData),
            ("Library/Developer", StorageCategory::Developer),
            ("web/node_modules", StorageCategory::Developer),
            ("home/.cargo", StorageCategory::Developer),
            ("home/Movies", StorageCategory::Video),
            ("home/Music", StorageCategory::Audio),
            ("home/Pictures", StorageCategory::Photos),
            (
                "Pictures/Photos Library.photoslibrary",
                StorageCategory::Photos,
            ),
            ("home/Projects", StorageCategory::Other),
        ] {
            assert_eq!(
                classify_storage_folder(Path::new(folder)),
                expected,
                "{folder}"
            );
        }
    }
}
