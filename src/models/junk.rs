//! Junk file categories

use serde::{Deserialize, Serialize};

/// Categories of junk files
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum JunkCategory {
    /// User cache files (~/Library/Caches)
    UserCache,
    /// System cache files (/Library/Caches)
    SystemCache,
    /// User log files (~/Library/Logs)
    UserLogFiles,
    /// System log files (/Library/Logs, /var/log)
    SystemLogFiles,
    /// Files in Trash
    Trash,
    /// Xcode build artifacts and simulator data
    XcodeJunk,
    /// Node.js packages and npm cache
    NodeModules,
    /// Rust build artifacts and cargo cache
    RustCache,
    /// Homebrew downloaded packages
    BrewCache,
    /// macOS update installers
    OldUpdates,
    /// Language resource files
    LanguageFiles,
    /// Browser cache and data
    BrowserCache,
    /// macOS system junk (.DS_Store, .localized, etc.)
    SystemJunk,
    /// iOS device backups
    IOSBackup,
    /// Mail attachments and downloads
    MailAttachments,
    /// Large files (user confirmation required)
    LargeFile,
    /// Old unused files (not accessed for a long time)
    OldFile,
    /// Duplicate files
    Duplicate,
    /// Similar images (perceptual hash match)
    SimilarImage,
}

impl JunkCategory {
    /// Get display name for the category
    pub fn display_name(&self) -> &'static str {
        match self {
            JunkCategory::UserCache => "User Cache Files",
            JunkCategory::SystemCache => "System Cache Files",
            JunkCategory::UserLogFiles => "User Log Files",
            JunkCategory::SystemLogFiles => "System Log Files",
            JunkCategory::Trash => "Trash",
            JunkCategory::XcodeJunk => "Xcode Junk",
            JunkCategory::NodeModules => "Node.js Modules",
            JunkCategory::RustCache => "Rust Build Cache",
            JunkCategory::BrewCache => "Homebrew Cache",
            JunkCategory::OldUpdates => "Old macOS Updates",
            JunkCategory::LanguageFiles => "Language Files",
            JunkCategory::BrowserCache => "Browser Cache",
            JunkCategory::SystemJunk => "System Junk",
            JunkCategory::IOSBackup => "iOS Backups",
            JunkCategory::MailAttachments => "Mail Attachments",
            JunkCategory::LargeFile => "Large Files",
            JunkCategory::OldFile => "Old Unused Files",
            JunkCategory::Duplicate => "Duplicates",
            JunkCategory::SimilarImage => "Similar Images",
        }
    }

    /// Get description for the category
    pub fn description(&self) -> &'static str {
        match self {
            JunkCategory::UserCache => "App caches in your user folder",
            JunkCategory::SystemCache => "System-level temporary and cache files",
            JunkCategory::UserLogFiles => "Application logs from your user folder",
            JunkCategory::SystemLogFiles => "System-level diagnostic and crash logs",
            JunkCategory::Trash => "Files waiting to be permanently deleted",
            JunkCategory::XcodeJunk => "Build artifacts, derived data, and iOS simulators",
            JunkCategory::NodeModules => "NPM packages and node_modules folders",
            JunkCategory::RustCache => "Cargo registry and target build artifacts",
            JunkCategory::BrewCache => "Downloaded package installers from Homebrew",
            JunkCategory::OldUpdates => "macOS system update installers",
            JunkCategory::LanguageFiles => "Unused localization resources",
            JunkCategory::BrowserCache => "Cached web pages, cookies, and browsing data",
            JunkCategory::SystemJunk => "macOS metadata files like .DS_Store",
            JunkCategory::IOSBackup => "Backup files from iPhone/iPad",
            JunkCategory::MailAttachments => "Downloaded email attachments",
            JunkCategory::LargeFile => "Files larger than 100MB",
            JunkCategory::OldFile => "Files not accessed for over a year",
            JunkCategory::Duplicate => "Identical copies of the same file",
            JunkCategory::SimilarImage => "Visually similar images detected by perceptual hashing",
        }
    }

    /// Check if this category is safe to auto-clean
    pub fn is_safe_auto_clean(&self) -> bool {
        matches!(
            self,
            JunkCategory::UserCache
                | JunkCategory::SystemCache
                | JunkCategory::UserLogFiles
                | JunkCategory::SystemLogFiles
                | JunkCategory::SystemJunk
                | JunkCategory::BrowserCache
        )
    }

    /// Check if this category requires user confirmation
    pub fn requires_confirmation(&self) -> bool {
        matches!(
            self,
            JunkCategory::XcodeJunk
                | JunkCategory::NodeModules
                | JunkCategory::RustCache
                | JunkCategory::BrewCache
                | JunkCategory::OldUpdates
                | JunkCategory::LanguageFiles
                | JunkCategory::IOSBackup
                | JunkCategory::MailAttachments
                | JunkCategory::LargeFile
                | JunkCategory::OldFile
                | JunkCategory::Duplicate
                | JunkCategory::SimilarImage
                | JunkCategory::Trash
        )
    }

    /// Get emoji icon for the category
    pub fn icon(&self) -> &'static str {
        match self {
            JunkCategory::UserCache => "👤",
            JunkCategory::SystemCache => "📦",
            JunkCategory::UserLogFiles => "📄",
            JunkCategory::SystemLogFiles => "📋",
            JunkCategory::Trash => "🗑️",
            JunkCategory::XcodeJunk => "⚙️",
            JunkCategory::NodeModules => "📦",
            JunkCategory::RustCache => "🦀",
            JunkCategory::BrewCache => "🍺",
            JunkCategory::OldUpdates => "🔄",
            JunkCategory::LanguageFiles => "🌐",
            JunkCategory::BrowserCache => "🌐",
            JunkCategory::SystemJunk => "🧹",
            JunkCategory::IOSBackup => "📱",
            JunkCategory::MailAttachments => "📎",
            JunkCategory::LargeFile => "📁",
            JunkCategory::OldFile => "📅",
            JunkCategory::Duplicate => "👯",
            JunkCategory::SimilarImage => "🖼️",
        }
    }
}

impl std::fmt::Display for JunkCategory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.icon(), self.display_name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_junk_category_display_name_all_variants() {
        // Ensure every variant has a non-empty display name
        let categories = [
            JunkCategory::UserCache,
            JunkCategory::SystemCache,
            JunkCategory::UserLogFiles,
            JunkCategory::SystemLogFiles,
            JunkCategory::Trash,
            JunkCategory::XcodeJunk,
            JunkCategory::NodeModules,
            JunkCategory::RustCache,
            JunkCategory::BrewCache,
            JunkCategory::OldUpdates,
            JunkCategory::LanguageFiles,
            JunkCategory::BrowserCache,
            JunkCategory::SystemJunk,
            JunkCategory::IOSBackup,
            JunkCategory::MailAttachments,
            JunkCategory::LargeFile,
            JunkCategory::OldFile,
            JunkCategory::Duplicate,
            JunkCategory::SimilarImage,
        ];
        for cat in &categories {
            assert!(
                !cat.display_name().is_empty(),
                "{cat:?} has empty display name"
            );
            assert!(
                !cat.description().is_empty(),
                "{cat:?} has empty description"
            );
            assert!(!cat.icon().is_empty(), "{cat:?} has empty icon");
        }
    }

    #[test]
    fn test_junk_category_safe_auto_clean() {
        // These should be safe to auto-clean
        assert!(JunkCategory::UserCache.is_safe_auto_clean());
        assert!(JunkCategory::SystemCache.is_safe_auto_clean());
        assert!(JunkCategory::SystemJunk.is_safe_auto_clean());
        assert!(JunkCategory::BrowserCache.is_safe_auto_clean());

        // These should NOT be safe to auto-clean
        assert!(!JunkCategory::IOSBackup.is_safe_auto_clean());
        assert!(!JunkCategory::LargeFile.is_safe_auto_clean());
        assert!(!JunkCategory::XcodeJunk.is_safe_auto_clean());
        assert!(!JunkCategory::Duplicate.is_safe_auto_clean());
    }

    #[test]
    fn test_junk_category_safe_and_confirm_are_exhaustive() {
        // Every variant should be either safe_auto_clean or requires_confirmation
        let categories = [
            JunkCategory::UserCache,
            JunkCategory::SystemCache,
            JunkCategory::UserLogFiles,
            JunkCategory::SystemLogFiles,
            JunkCategory::Trash,
            JunkCategory::XcodeJunk,
            JunkCategory::NodeModules,
            JunkCategory::RustCache,
            JunkCategory::BrewCache,
            JunkCategory::OldUpdates,
            JunkCategory::LanguageFiles,
            JunkCategory::BrowserCache,
            JunkCategory::SystemJunk,
            JunkCategory::IOSBackup,
            JunkCategory::MailAttachments,
            JunkCategory::LargeFile,
            JunkCategory::OldFile,
            JunkCategory::Duplicate,
            JunkCategory::SimilarImage,
        ];
        for cat in &categories {
            assert!(
                cat.is_safe_auto_clean() || cat.requires_confirmation(),
                "{cat:?} is neither safe_auto_clean nor requires_confirmation"
            );
        }
    }

    #[test]
    fn test_junk_category_display_impl() {
        let cat = JunkCategory::UserCache;
        let display = format!("{cat}");
        assert!(display.contains("User Cache Files"));
    }

    #[test]
    fn test_junk_category_serde_roundtrip() {
        let cat = JunkCategory::XcodeJunk;
        let json = serde_json::to_string(&cat).unwrap();
        let parsed: JunkCategory = serde_json::from_str(&json).unwrap();
        assert_eq!(cat, parsed);
    }

    #[test]
    fn test_junk_category_copy() {
        let cat = JunkCategory::SystemCache;
        let copy = cat; // Copy
        assert_eq!(cat, copy); // original still usable
    }
}
