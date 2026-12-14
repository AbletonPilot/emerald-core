//! Junk file detection rules for macOS
//!
//! Defines patterns and rules for identifying junk files:
//! - System caches
//! - Application caches
//! - Log files
//! - Temporary files
//! - Development artifacts

use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime};

use crate::utils::{CommandRunner, SystemCommandRunner};

use tracing::debug;

use crate::models::JunkCategory;

// ─── Vital cache protection ───────────────────────────────────────

/// Bundle IDs / path fragments for caches that are expensive to rebuild
/// or critical for app functionality. These are never flagged as junk.
static VITAL_CACHE_PATTERNS: &[&str] = &[
    // Font caches — hours to rebuild on large font libraries
    "com.apple.ATS",
    "ATS/",
    // CloudKit / iCloud sync state
    "CloudKit/",
    "com.apple.cloudd/",
    // Spotlight metadata
    ".Spotlight-V100",
    // Safari / WebKit compiled resources (not regular cache)
    "com.apple.Safari/WebKitCache",
    // Keychain / auth token stores
    "com.apple.keychainaccess",
    // Xcode index (hours to rebuild for large projects)
    "com.apple.dt.Xcode/Index",
    // JetBrains IDE caches (project index, huge rebuild cost)
    "JetBrains/",
    // Core Data / CloudKit mirroring
    "com.apple.CoreData",
    // Notification state
    "com.apple.notificationcenterui",
];

/// File extensions that indicate stateful data (databases, plists)
/// living inside a cache directory. Deleting these can corrupt app state.
static VITAL_EXTENSIONS: &[&str] = &[
    "sqlite",
    "sqlite-wal",
    "sqlite-shm",
    "db",
    "db-wal",
    "db-shm",
    "realm",
    "realm.lock",
];

/// Minimum age (seconds) for a cache to be considered cleanable.
/// Caches modified within this window likely belong to a running app.
const CACHE_MIN_AGE_SECS: u64 = 3600; // 1 hour

/// Maximum depth to walk upward from a node_modules entry when searching
/// for the enclosing `package.json`. Bounded to avoid pathological paths.
const NODE_PROJECT_WALK_UP_LIMIT: usize = 8;

/// A node_modules tree whose `package.json` was touched within this window
/// is considered an "active project" and protected from cleaning.
const NODE_ACTIVE_PROJECT_SECS: u64 = 30 * 24 * 3600; // 30 days

/// Executable names whose running presence indicates Xcode build activity
/// against the DerivedData cache. Checked via `pgrep -x`.
const XCODE_ACTIVE_PROCESSES: &[&str] = &["xcodebuild", "Xcode", "swift-frontend", "swift-build"];

/// Junk file detector with macOS-specific rules
#[derive(Clone)]
pub struct JunkDetector {
    /// Paths that should never be deleted
    protected_paths: Vec<&'static str>,
    /// Junk file patterns by category
    junk_patterns: &'static [JunkPattern],
    /// Command runner used for `pgrep` (Xcode build activity probe).
    runner: Arc<dyn CommandRunner>,
    /// One process snapshot per scan; never spawn `pgrep` for every file.
    xcode_build_active: Arc<OnceLock<bool>>,
}

impl std::fmt::Debug for JunkDetector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JunkDetector")
            .field("protected_paths_len", &self.protected_paths.len())
            .field("junk_patterns_len", &self.junk_patterns.len())
            // `runner` is a trait object — show only its presence, not contents.
            .field("runner", &"<CommandRunner>")
            .field("xcode_build_active", &self.xcode_build_active.get())
            .finish()
    }
}

/// Pattern for identifying junk files
#[derive(Debug, Clone)]
pub struct JunkPattern {
    pub category: JunkCategory,
    pub paths: &'static [&'static str],
    pub extensions: &'static [&'static str],
    pub names: &'static [&'static str],
    pub description: &'static str,
}

impl JunkDetector {
    /// Create a new JunkDetector with default macOS rules
    pub fn new() -> Self {
        Self::with_runner(Arc::new(SystemCommandRunner::new()))
    }

    /// Construct a [`JunkDetector`] with a caller-supplied [`CommandRunner`].
    ///
    /// Unit tests stage a `MockRunner` here to drive `pgrep` (Xcode build
    /// probe) without shelling out. Production code uses [`Self::new`] which
    /// injects the default [`crate::utils::SystemCommandRunner`].
    #[must_use]
    pub fn with_runner(runner: Arc<dyn CommandRunner>) -> Self {
        debug!("Initializing JunkDetector with macOS rules");

        Self {
            protected_paths: Self::default_protected_paths(),
            junk_patterns: Self::default_junk_patterns(),
            runner,
            xcode_build_active: Arc::new(OnceLock::new()),
        }
    }

    /// Check if a path is protected and should never be deleted.
    ///
    /// Protected paths are defined in `default_protected_paths()` and include
    /// system directories (`/System`, `/usr`, `/bin`, `/sbin`) and user-critical
    /// folders (`~/Documents`, `~/.ssh`, etc.).
    #[must_use]
    pub fn is_protected(&self, path: &Path) -> bool {
        // Allow System cache directories explicitly — these are safe to clean
        if path.starts_with("/System/Library/Caches") {
            return false;
        }

        let home_dir = crate::home_dir();

        for protected in &self.protected_paths {
            let expanded_path = if let Some(stripped) = protected.strip_prefix("~/") {
                if let Some(ref home) = home_dir {
                    home.join(stripped)
                } else {
                    continue;
                }
            } else {
                Path::new(protected).to_path_buf()
            };

            if path.starts_with(&expanded_path) {
                return true;
            }
        }

        false
    }

    /// A folder at or inside a vital cache location (patterns only: a folder's own write time
    /// says nothing about its files).
    pub(crate) fn is_vital_cache_folder(path: &Path) -> bool {
        let inside = path.join("");
        let inside = inside.to_string_lossy();
        VITAL_CACHE_PATTERNS
            .iter()
            .any(|pattern| inside.contains(pattern))
    }

    /// Check if a cache file is vital and should be protected from cleaning.
    ///
    /// A cache is "vital" if any of the following hold:
    /// 1. Its path matches a known expensive-to-rebuild bundle ID or pattern.
    /// 2. It has a database-like extension (`.sqlite`, `.db`, `.realm`).
    /// 3. It was modified within the last hour (likely belongs to a running app).
    #[must_use]
    pub fn is_vital_cache(path: &Path) -> bool {
        let path_str = path.to_string_lossy();

        // Check known vital cache patterns
        for pattern in VITAL_CACHE_PATTERNS {
            if path_str.contains(pattern) {
                return true;
            }
        }

        // Check stateful database extensions
        if let Some(ext) = path.extension() {
            let ext_lower = ext.to_string_lossy().to_lowercase();
            if VITAL_EXTENSIONS.iter().any(|v| *v == ext_lower) {
                return true;
            }
        }

        // Also check compound extensions like "db-wal" via file name
        if let Some(name) = path.file_name() {
            let name_str = name.to_string_lossy();
            if name_str.ends_with(".sqlite-wal")
                || name_str.ends_with(".sqlite-shm")
                || name_str.ends_with(".db-wal")
                || name_str.ends_with(".db-shm")
                || name_str.ends_with(".realm.lock")
            {
                return true;
            }
        }

        // Protect recently-modified caches (running app likely owns them)
        if let Ok(metadata) = path.symlink_metadata() {
            if let Ok(mtime) = metadata.modified() {
                let age = SystemTime::now()
                    .duration_since(mtime)
                    .unwrap_or(Duration::MAX);
                if age.as_secs() < CACHE_MIN_AGE_SECS {
                    return true;
                }
            }
        }

        false
    }

    /// Check whether a `node_modules` entry belongs to an **active project**.
    ///
    /// Walks up from `path` (bounded) looking for a sibling `package.json`.
    /// If that manifest was modified within `NODE_ACTIVE_PROJECT_SECS` the
    /// project is considered active and the contents must not be flagged
    /// as junk. Absent or old manifests fall through to normal cleaning.
    #[must_use]
    pub fn is_active_node_project(path: &Path) -> bool {
        let mut current = path;
        for _ in 0..NODE_PROJECT_WALK_UP_LIMIT {
            let Some(parent) = current.parent() else {
                return false;
            };
            // When we step out of the first node_modules segment, the parent
            // is the project root — look for its package.json.
            if parent.file_name().is_some_and(|n| n == "node_modules") {
                if let Some(project_root) = parent.parent() {
                    let manifest = project_root.join("package.json");
                    if let Ok(metadata) = manifest.metadata() {
                        if let Ok(mtime) = metadata.modified() {
                            let age = SystemTime::now()
                                .duration_since(mtime)
                                .unwrap_or(Duration::MAX);
                            return age.as_secs() < NODE_ACTIVE_PROJECT_SECS;
                        }
                    }
                }
                return false;
            }
            current = parent;
        }
        false
    }

    /// Check whether an Xcode build process is currently running.
    ///
    /// DerivedData is safe to delete *only* when no active build is touching
    /// it. Uses `pgrep -x` against a small allowlist. Returns false on any
    /// command failure (fail-open: cleaning proceeds unless we can confirm
    /// a build is running).
    #[must_use]
    pub fn is_xcode_build_active(&self) -> bool {
        *self
            .xcode_build_active
            .get_or_init(|| self.probe_xcode_build_active())
    }

    fn probe_xcode_build_active(&self) -> bool {
        for name in XCODE_ACTIVE_PROCESSES {
            let matched = self
                .runner
                .run("pgrep", &["-x", name])
                .map(|out| out.success && !out.stdout.is_empty())
                .unwrap_or(false);
            if matched {
                debug!("Xcode build active: {name} process detected");
                return true;
            }
        }
        false
    }

    /// Detect junk category for a given path
    #[must_use]
    pub fn detect_category(&self, path: &Path) -> Option<JunkCategory> {
        if self.is_protected(path) {
            return None;
        }

        let path_str = path.to_string_lossy();
        let file_name = path.file_name()?.to_string_lossy();
        let extension = path.extension().map(|e| e.to_string_lossy().to_lowercase());

        // Expand ~ to home directory for accurate matching
        let home_dir = crate::home_dir()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();

        // Detect unused language resource bundles (.lproj) in app bundles.
        // Always protect Base.lproj and en.lproj — these are required for
        // apps to function and must never be flagged as junk.
        {
            // Explicit guard: Base.lproj and en.lproj are never junk
            if path_str.contains("/Base.lproj/") || path_str.contains("/en.lproj/") {
                return None;
            }

            let lang_dirs = [
                "ja", "fr", "de", "es", "it", "pt", "pt_BR", "pt_PT", "zh_CN", "zh_TW", "ru", "nl",
                "ar", "he", "th", "vi", "id", "ms", "tr", "pl", "uk", "cs", "sk", "hu", "ro", "hr",
                "el", "da", "fi", "nb", "sv", "ca", "es_419", "no", "ko",
            ];
            let user_langs = Self::preferred_languages();
            for lang in &lang_dirs {
                let lproj = format!("/{lang}.lproj/");
                if path_str.contains(&lproj) {
                    // Keep .lproj directories for the user's preferred languages
                    if user_langs.iter().any(|ul| ul == lang) {
                        continue;
                    }
                    return Some(JunkCategory::LanguageFiles);
                }
            }
        }

        for pattern in self.junk_patterns {
            // Check path patterns
            for junk_path in pattern.paths {
                let expanded_path = if junk_path.starts_with("~/") {
                    junk_path.replace("~/", &format!("{home_dir}/"))
                } else {
                    junk_path.to_string()
                };

                if path_str.contains(&expanded_path) {
                    // Protect vital caches from being flagged as junk
                    if matches!(
                        pattern.category,
                        JunkCategory::UserCache | JunkCategory::SystemCache
                    ) && Self::is_vital_cache(path)
                    {
                        debug!("Vital cache protected: {:?}", path);
                        return None;
                    }
                    // Protect node_modules belonging to an active project
                    if matches!(pattern.category, JunkCategory::NodeModules)
                        && Self::is_active_node_project(path)
                    {
                        debug!("Active node project protected: {:?}", path);
                        return None;
                    }
                    // Protect DerivedData while Xcode/xcodebuild is running
                    if matches!(pattern.category, JunkCategory::XcodeJunk)
                        && path_str.contains("/DerivedData/")
                        && self.is_xcode_build_active()
                    {
                        debug!("Active Xcode build protected: {:?}", path);
                        return None;
                    }
                    return Some(pattern.category);
                }
            }

            // Check file extensions
            if let Some(ref ext) = extension {
                if pattern.extensions.contains(&ext.as_ref()) {
                    return Some(pattern.category);
                }
            }

            // Check file names
            for name in pattern.names {
                if file_name == *name || file_name.starts_with(name) {
                    return Some(pattern.category);
                }
            }
        }

        None
    }

    /// Get all junk patterns for scanning
    #[must_use]
    pub fn patterns(&self) -> &[JunkPattern] {
        self.junk_patterns
    }

    /// Get all root paths to scan for junk
    pub fn junk_root_paths() -> Vec<String> {
        let home = crate::home_dir()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();

        vec![
            // User caches and logs
            format!("{}/Library/Caches", home),
            format!("{}/Library/Logs", home),
            format!("{}/.Trash", home),
            // System caches and logs (requires Full Disk Access)
            "/Library/Caches".to_string(),
            "/System/Library/Caches".to_string(),
            "/Library/Logs".to_string(),
            "/private/var/log".to_string(),
            "/private/var/folders".to_string(),
            // Developer caches - only safe ones
            format!("{}/Library/Developer/Xcode", home),
            format!("{}/.cargo/registry/cache", home),
            format!("{}/Library/Caches/Homebrew", home),
            // Updates
            format!("{}/Library/Updates", home),
            format!("{}/Library/Application Support/Google/GoogleUpdater", home),
            // Language Files
            "/System/Library/Frameworks".to_string(),
            "/Library/Apple/Library/Bundles".to_string(),
        ]
    }

    /// Default protected paths that should NEVER be deleted
    fn default_protected_paths() -> Vec<&'static str> {
        vec![
            "/System",
            "/usr",
            "/bin",
            "/sbin",
            "/Library/Apple",
            "/Applications/Utilities",
            "~/Documents",
            "~/Desktop",
            "~/Pictures",
            "~/Music",
            "~/Movies",
            "~/.ssh",
            "~/.gnupg",
            "~/.config",
            "/private/var/db",
        ]
    }

    /// Default junk file patterns for macOS (static slice, zero allocation).
    fn default_junk_patterns() -> &'static [JunkPattern] {
        static PATTERNS: &[JunkPattern] = &[
            // User Cache
            JunkPattern {
                category: JunkCategory::UserCache,
                paths: &["~/Library/Caches/"],
                extensions: &[],
                names: &[],
                description: "User-level cache files",
            },
            // System Cache
            JunkPattern {
                category: JunkCategory::SystemCache,
                paths: &[
                    "/Library/Caches/",
                    "/System/Library/Caches/",
                    "/private/var/folders/",
                ],
                extensions: &[],
                names: &[],
                description: "System-level cache files",
            },
            // User Log Files - only user-level logs
            JunkPattern {
                category: JunkCategory::UserLogFiles,
                paths: &["~/Library/Logs/"],
                extensions: &["log", "crash", "diag"],
                names: &[],
                description: "User application log files",
            },
            // System Log Files - system-level logs
            JunkPattern {
                category: JunkCategory::SystemLogFiles,
                paths: &["/Library/Logs/", "/private/var/log/"],
                extensions: &["log", "crash", "diag", "bz2"],
                names: &[],
                description: "System diagnostic and crash logs",
            },
            // Trash
            JunkPattern {
                category: JunkCategory::Trash,
                paths: &["/.Trash/", "~/.Trash/"],
                extensions: &[],
                names: &[],
                description: "Files in Trash",
            },
            // Xcode Junk - all Xcode caches and derived data
            JunkPattern {
                category: JunkCategory::XcodeJunk,
                paths: &[
                    "~/Library/Developer/Xcode/DerivedData/",
                    "~/Library/Developer/Xcode/Archives/",
                    "~/Library/Developer/Xcode/iOS DeviceSupport/",
                    "~/Library/Caches/com.apple.dt.Xcode/",
                ],
                extensions: &[],
                names: &[],
                description: "Xcode build artifacts and caches (safe to delete)",
            },
            // Node.js Modules
            JunkPattern {
                category: JunkCategory::NodeModules,
                paths: &["/node_modules/", "/.npm/", "~/Library/Caches/npm/"],
                extensions: &[],
                names: &[],
                description: "NPM packages and node_modules",
            },
            // Rust Cache
            JunkPattern {
                category: JunkCategory::RustCache,
                paths: &[
                    "/.cargo/registry/cache/",
                    "/target/debug/",
                    "/target/release/",
                    "~/.cargo/registry/",
                ],
                extensions: &["rlib", "rmeta"],
                names: &[],
                description: "Rust build artifacts and Cargo cache",
            },
            // Homebrew Cache
            JunkPattern {
                category: JunkCategory::BrewCache,
                paths: &["/Caches/Homebrew/", "~/Library/Caches/Homebrew/"],
                extensions: &[],
                names: &[],
                description: "Homebrew package downloads",
            },
            // Old macOS Updates and app updaters
            JunkPattern {
                category: JunkCategory::OldUpdates,
                paths: &[
                    "~/Library/Updates/",
                    "/Library/Updates/",
                    "~/Library/Application Support/Google/GoogleUpdater/",
                    "~/Library/Caches/com.google.GoogleUpdater/",
                ],
                extensions: &[],
                names: &[],
                description: "System and application update installers",
            },
            // Browser Data
            JunkPattern {
                category: JunkCategory::BrowserCache,
                paths: &[
                    "/Google/Chrome/Default/Cache/",
                    "/Google/Chrome/Default/Code Cache/",
                    "/Firefox/Profiles/",
                    "/Safari/",
                ],
                extensions: &[],
                names: &[],
                description: "Browser cache and temporary data",
            },
            // System Junk
            JunkPattern {
                category: JunkCategory::SystemJunk,
                paths: &[],
                extensions: &["tmp", "temp", "swp", "swo"],
                names: &[
                    ".DS_Store",
                    ".localized",
                    ".Spotlight-V100",
                    ".Trashes",
                    "._",
                ],
                description: "macOS system junk files",
            },
            // iOS Backups
            JunkPattern {
                category: JunkCategory::IOSBackup,
                paths: &["/MobileSync/Backup/"],
                extensions: &[],
                names: &[],
                description: "iOS device backups",
            },
            // Mail Attachments
            JunkPattern {
                category: JunkCategory::MailAttachments,
                paths: &[
                    "~/Library/Mail Downloads/",
                    "~/Library/Containers/com.apple.mail/",
                ],
                extensions: &[],
                names: &[],
                description: "Mail attachments and downloads",
            },
        ];
        PATTERNS
    }
}

impl Default for JunkDetector {
    fn default() -> Self {
        Self::new()
    }
}

/// Cached preferred languages from the system
static PREFERRED_LANGUAGES: OnceLock<Vec<String>> = OnceLock::new();

impl JunkDetector {
    /// Get the user's preferred languages from macOS.
    ///
    /// Queries `AppleLanguages` via the Core Foundation preferences API
    /// (`CFPreferencesCopyAppValue`) on macOS. Results are cached for the
    /// process lifetime. Falls back to `["en"]` on non-macOS targets or
    /// when the preference is missing/unreadable.
    fn preferred_languages() -> &'static Vec<String> {
        PREFERRED_LANGUAGES.get_or_init(|| {
            let tags = read_apple_languages();
            if tags.is_empty() {
                tracing::debug!("Failed to read AppleLanguages, defaulting to [en]");
                vec!["en".to_string()]
            } else {
                parse_language_tags(tags.iter().map(String::as_str))
            }
        })
    }
}

/// Parse BCP 47 language tags into Apple `.lproj` directory stems.
///
/// - `"en-US"` → `"en"`
/// - `"zh-Hant-TW"` → `"zh_TW"`
/// - `"en"` → `"en"`
fn parse_language_tags<'a, I: IntoIterator<Item = &'a str>>(tags: I) -> Vec<String> {
    tags.into_iter()
        .filter_map(|tag| {
            let trimmed = tag.trim();
            if trimmed.is_empty() {
                return None;
            }
            let parts: Vec<&str> = trimmed.split('-').collect();
            match parts.len() {
                1 => Some(parts[0].to_string()),
                2 => Some(parts[0].to_string()),
                _ => {
                    let lang = parts[0];
                    let region = parts.last().copied().unwrap_or("");
                    Some(format!("{lang}_{region}"))
                }
            }
        })
        .collect()
}

/// Read `AppleLanguages` from CFPreferences (macOS only). Returns empty
/// vector on non-macOS targets or when the preference cannot be resolved.
#[cfg(target_os = "macos")]
fn read_apple_languages() -> Vec<String> {
    use core_foundation::array::{CFArrayGetCount, CFArrayGetValueAtIndex, CFArrayRef};
    use core_foundation::base::{CFRelease, CFTypeRef, TCFType};
    use core_foundation::propertylist::CFPropertyListRef;
    use core_foundation::string::{CFString, CFStringRef};

    // CFPreferences symbols are not re-exported by `core-foundation` 0.9's
    // high-level wrappers, so we declare the minimal FFI surface here.
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFPreferencesCurrentApplication: CFStringRef;
        fn CFPreferencesCopyAppValue(
            key: CFStringRef,
            application_id: CFStringRef,
        ) -> CFPropertyListRef;
        fn CFGetTypeID(cf: CFTypeRef) -> usize;
        fn CFArrayGetTypeID() -> usize;
        fn CFStringGetTypeID() -> usize;
    }

    let key = CFString::new("AppleLanguages");

    // SAFETY: `CFPreferencesCopyAppValue` returns an owned CFTypeRef (may be
    // null). We release it via `CFRelease` before returning. The key CFString
    // is owned locally and outlives the call.
    let raw: CFPropertyListRef = unsafe {
        CFPreferencesCopyAppValue(key.as_concrete_TypeRef(), kCFPreferencesCurrentApplication)
    };
    if raw.is_null() {
        return Vec::new();
    }

    // SAFETY: `raw` is non-null. Verify it is actually a CFArray before
    // iterating, otherwise release and return empty.
    let is_array = unsafe { CFGetTypeID(raw as CFTypeRef) == CFArrayGetTypeID() };
    if !is_array {
        unsafe { CFRelease(raw as CFTypeRef) };
        return Vec::new();
    }

    let array = raw as CFArrayRef;
    let string_type_id = unsafe { CFStringGetTypeID() };
    // SAFETY: `array` has been verified as a CFArray.
    let count = unsafe { CFArrayGetCount(array) };
    let mut out = Vec::with_capacity(count.max(0) as usize);

    for i in 0..count {
        // SAFETY: `0 <= i < count`; the returned pointer is a borrowed
        // (unretained) CFTypeRef owned by the array.
        let item = unsafe { CFArrayGetValueAtIndex(array, i) } as CFTypeRef;
        if item.is_null() {
            continue;
        }
        // SAFETY: `item` is non-null; only convert to CFString if its type
        // matches CFStringGetTypeID.
        let is_string = unsafe { CFGetTypeID(item) == string_type_id };
        if !is_string {
            continue;
        }
        // SAFETY: borrowed reference — wrap with the get rule so CFString's
        // Drop does not over-release.
        let s = unsafe { CFString::wrap_under_get_rule(item as CFStringRef) };
        out.push(s.to_string());
    }

    // SAFETY: `raw` was returned with a +1 retain from CFPreferencesCopyAppValue.
    unsafe { CFRelease(raw as CFTypeRef) };
    out
}

#[cfg(not(target_os = "macos"))]
fn read_apple_languages() -> Vec<String> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn test_protected_system_paths() {
        let detector = JunkDetector::new();

        assert!(detector.is_protected(Path::new("/System/Library/something")));
        assert!(detector.is_protected(Path::new("/usr/bin/ls")));
        assert!(detector.is_protected(Path::new("/bin/sh")));
        assert!(detector.is_protected(Path::new("/sbin/mount")));
    }

    #[test]
    fn test_protected_user_paths_expanded() {
        let detector = JunkDetector::new();

        if let Some(home) = crate::home_dir() {
            let docs = home.join("Documents/important.doc");
            assert!(
                detector.is_protected(&docs),
                "~/Documents should be protected"
            );

            let ssh = home.join(".ssh/id_rsa");
            assert!(detector.is_protected(&ssh), "~/.ssh should be protected");

            let desktop = home.join("Desktop/file.txt");
            assert!(
                detector.is_protected(&desktop),
                "~/Desktop should be protected"
            );

            let config = home.join(".config/app/settings.json");
            assert!(
                detector.is_protected(&config),
                "~/.config should be protected"
            );
        }
    }

    #[test]
    fn test_not_protected_cache_paths() {
        let detector = JunkDetector::new();
        assert!(!detector.is_protected(Path::new("/Users/test/Library/Caches/com.app")));
    }

    #[test]
    fn test_system_cache_allowed() {
        let detector = JunkDetector::new();
        assert!(!detector.is_protected(Path::new("/System/Library/Caches/com.apple.something")));
    }

    #[test]
    fn test_detect_ds_store() {
        let detector = JunkDetector::new();
        let path = PathBuf::from("/Users/test/Documents/.DS_Store");

        let category = detector.detect_category(&path);
        assert!(category.is_some(), "DS_Store should be detected as junk");
    }

    #[test]
    fn test_detect_user_cache() {
        let detector = JunkDetector::new();

        if let Some(home) = crate::home_dir() {
            let cache_file = home.join("Library/Caches/com.example.app/data.cache");
            let category = detector.detect_category(&cache_file);
            assert_eq!(category, Some(JunkCategory::UserCache));
        }
    }

    #[test]
    fn test_detect_system_cache() {
        let detector = JunkDetector::new();
        let path = PathBuf::from("/Library/Caches/com.apple.something/data");
        let category = detector.detect_category(&path);
        assert_eq!(category, Some(JunkCategory::SystemCache));
    }

    #[test]
    fn test_detect_language_files() {
        let detector = JunkDetector::new();
        // /System/ paths are protected — test with an app bundle path instead
        let path = PathBuf::from(
            "/Applications/Safari.app/Contents/Resources/ja.lproj/Accessibility.strings",
        );
        let category = detector.detect_category(&path);
        assert_eq!(category, Some(JunkCategory::LanguageFiles));
    }

    #[test]
    fn test_base_lproj_always_protected() {
        let detector = JunkDetector::new();
        // Base.lproj must never be flagged as junk
        let path = PathBuf::from(
            "/Applications/Safari.app/Contents/Resources/Base.lproj/Main.storyboardc",
        );
        assert_eq!(detector.detect_category(&path), None);
    }

    #[test]
    fn test_en_lproj_always_protected() {
        let detector = JunkDetector::new();
        // en.lproj must never be flagged as junk
        let path = PathBuf::from(
            "/Applications/Safari.app/Contents/Resources/en.lproj/Localizable.strings",
        );
        assert_eq!(detector.detect_category(&path), None);
    }

    #[test]
    fn parse_language_tags_extracts_primary_language() {
        let out = parse_language_tags(["en-US", "ko-KR", "ja-JP"]);
        assert_eq!(out, vec!["en", "ko", "ja"]);
    }

    #[test]
    fn parse_language_tags_handles_plain_language_codes() {
        let out = parse_language_tags(["en", "ko"]);
        assert_eq!(out, vec!["en", "ko"]);
    }

    #[test]
    fn parse_language_tags_formats_script_region_triples() {
        // zh-Hant-TW must round-trip to zh_TW so the .lproj guard can match.
        let out = parse_language_tags(["zh-Hant-TW", "zh-Hans-CN"]);
        assert_eq!(out, vec!["zh_TW", "zh_CN"]);
    }

    #[test]
    fn parse_language_tags_skips_empty_tags() {
        let out = parse_language_tags(["", "  ", "en-US"]);
        assert_eq!(out, vec!["en"]);
    }

    #[test]
    fn parse_language_tags_trims_whitespace() {
        let out = parse_language_tags(["  en-US  "]);
        assert_eq!(out, vec!["en"]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn read_apple_languages_returns_values_on_macos() {
        // The system under test always has AppleLanguages configured; even a
        // freshly-imaged account falls back to ["en"]. We don't assert on the
        // exact contents — only that CFPreferences path did not panic and
        // produced a non-empty list (or an explicitly empty one if the pref
        // is somehow missing, in which case the caller falls back to ["en"]).
        let langs = read_apple_languages();
        for tag in &langs {
            assert!(!tag.is_empty(), "language tag should not be empty");
        }
    }

    #[test]
    fn test_junk_root_paths_not_empty() {
        let paths = JunkDetector::junk_root_paths();
        assert!(!paths.is_empty());
        assert!(paths.iter().any(|p| p.contains("Caches")));
        assert!(paths.iter().any(|p| p.contains("Logs")));
    }

    #[test]
    fn test_patterns_not_empty() {
        let detector = JunkDetector::new();
        assert!(!detector.patterns().is_empty());
    }

    #[test]
    fn test_default_impl() {
        let detector = JunkDetector::default();
        assert!(!detector.patterns().is_empty());
    }

    // ── Vital cache protection tests ───────────────────────────────

    #[test]
    fn test_vital_cache_font_cache_protected() {
        let path = Path::new("/Users/test/Library/Caches/com.apple.ATS/font_cache.db");
        assert!(JunkDetector::is_vital_cache(path));
    }

    #[test]
    fn test_vital_cache_jetbrains_protected() {
        let path = Path::new("/Users/test/Library/Caches/JetBrains/IntelliJIdea2024/caches/index");
        assert!(JunkDetector::is_vital_cache(path));
    }

    #[test]
    fn test_vital_cache_sqlite_extension_protected() {
        let path = Path::new("/Users/test/Library/Caches/com.example.app/data.sqlite");
        assert!(JunkDetector::is_vital_cache(path));
    }

    #[test]
    fn test_vital_cache_db_wal_protected() {
        let path = Path::new("/Users/test/Library/Caches/com.example.app/store.db-wal");
        assert!(JunkDetector::is_vital_cache(path));
    }

    #[test]
    fn test_vital_cache_cloudkit_protected() {
        let path = Path::new("/Users/test/Library/Caches/CloudKit/com.apple.notes");
        assert!(JunkDetector::is_vital_cache(path));
    }

    #[test]
    fn test_vital_cache_regular_cache_not_vital() {
        // A plain .cache file in a random app cache dir is NOT vital
        let path = Path::new("/Users/test/Library/Caches/com.example.app/images/thumb.jpg");
        // Only vital if recently modified — this non-existent path will not have recent mtime
        assert!(!JunkDetector::is_vital_cache(path));
    }

    #[test]
    fn test_vital_cache_recently_modified_protected() {
        // Create a real temp file to test the mtime check
        let temp_dir = tempfile::TempDir::new().unwrap();
        let recent_file = temp_dir.path().join("recent.cache");
        std::fs::write(&recent_file, b"data").unwrap();
        // File was just created → modified < 1 hour ago → vital
        assert!(JunkDetector::is_vital_cache(&recent_file));
    }

    #[test]
    fn test_vital_cache_integrated_with_detect_category() {
        let detector = JunkDetector::new();
        if let Some(home) = crate::home_dir() {
            // A sqlite file in user cache should be protected (vital)
            let vital = home.join("Library/Caches/com.example.app/state.sqlite");
            assert_eq!(
                detector.detect_category(&vital),
                None,
                "vital cache (sqlite) should not be flagged as junk"
            );

            // A regular cache file (old enough, non-vital pattern) should be junk
            // We can't easily test the "old file" case without manipulating mtime,
            // but we can verify that a non-existent path with a non-vital extension
            // would be detected as cache:
            let regular = home.join("Library/Caches/com.example.app/images/old_thumb.jpg");
            // This path doesn't exist, so mtime check won't trigger vital protection
            assert_eq!(
                detector.detect_category(&regular),
                Some(JunkCategory::UserCache),
                "regular cache file should be flagged as junk"
            );
        }
    }

    #[test]
    fn test_active_node_project_recent_manifest_protected() {
        let tmp = tempfile::TempDir::new().unwrap();
        let project = tmp.path().join("my-app");
        let modules = project.join("node_modules");
        std::fs::create_dir_all(modules.join("react/dist")).unwrap();
        // Fresh package.json == active project
        std::fs::write(project.join("package.json"), "{}").unwrap();

        let nested = modules.join("react/dist/index.js");
        assert!(
            JunkDetector::is_active_node_project(&nested),
            "fresh package.json should mark project as active"
        );
    }

    #[test]
    fn test_active_node_project_missing_manifest_not_protected() {
        let tmp = tempfile::TempDir::new().unwrap();
        let project = tmp.path().join("orphan");
        let modules = project.join("node_modules");
        std::fs::create_dir_all(modules.join("lodash")).unwrap();
        // No package.json — tree is an orphan, safe to clean
        let nested = modules.join("lodash/index.js");
        assert!(!JunkDetector::is_active_node_project(&nested));
    }

    #[test]
    fn test_active_node_project_non_node_path_returns_false() {
        let tmp = tempfile::TempDir::new().unwrap();
        let stray = tmp.path().join("foo/bar/baz.txt");
        assert!(!JunkDetector::is_active_node_project(&stray));
    }

    #[test]
    fn test_xcode_build_active_returns_bool() {
        // We cannot assert the *value* without fixture-controlled process
        // state, but the call must be safe and fail closed (fail-open to
        // false) on any environment.
        let _ = JunkDetector::new().is_xcode_build_active();
    }

    // ── Property-based tests (proptest) ─────────────────────────────

    use proptest::prelude::*;

    /// Absolute-path protected prefixes guaranteed to be rejected for any
    /// descendant (must NOT match substring-wise — only component-wise).
    /// `/System` is handled specially because `/System/Library/Caches` is an
    /// allowed subtree (see `is_protected`).
    const ABS_PROTECTED_PREFIXES: &[&str] = &[
        "/usr",
        "/bin",
        "/sbin",
        "/Library/Apple",
        "/Applications/Utilities",
        "/private/var/db",
    ];

    /// Path components that look like protected prefixes but are not
    /// (substring-match would false-positive — component-match must not).
    const NON_PROTECTED_LOOKALIKES: &[&str] = &[
        "/usrlocal/share",
        "/binaries/foo",
        "/sbinutils/bar",
        "/Systemx/Library/File",
        "/Applications/Utilities-Extended/app",
        "/Library/AppleWatch", // starts with "/Library/Apple" as substring
    ];

    // Any path segment under an absolute protected prefix must be `is_protected`.
    // Uses arbitrary ASCII path tails to guarantee no accidental cache-override.
    fn sanitized_tail() -> impl Strategy<Value = String> {
        // Restrict to printable ASCII excluding '/' to keep one deterministic
        // prefix boundary. Bounded length keeps proptest fast on the filesystem.
        proptest::collection::vec(
            proptest::char::ranges(
                vec!['a'..='z', 'A'..='Z', '0'..='9', '.'..='.', '_'..='_'].into(),
            ),
            1..40,
        )
        .prop_map(|chars| chars.into_iter().collect::<String>())
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        /// Every absolute protected prefix must protect all descendants.
        #[test]
        fn prop_abs_prefix_always_protects_descendants(
            idx in 0usize..ABS_PROTECTED_PREFIXES.len(),
            tail in sanitized_tail(),
        ) {
            let detector = JunkDetector::new();
            let prefix = ABS_PROTECTED_PREFIXES[idx];
            let path = format!("{prefix}/{tail}");
            prop_assert!(
                detector.is_protected(Path::new(&path)),
                "path {path:?} under {prefix:?} must be protected"
            );
        }

        /// Paths that merely share a substring with a protected prefix but
        /// have a different component MUST NOT be protected (BUG-CRIT in 0.1).
        #[test]
        fn prop_lookalike_paths_not_protected(
            idx in 0usize..NON_PROTECTED_LOOKALIKES.len(),
            tail in sanitized_tail(),
        ) {
            let detector = JunkDetector::new();
            let base = NON_PROTECTED_LOOKALIKES[idx];
            let path = format!("{base}/{tail}");
            prop_assert!(
                !detector.is_protected(Path::new(&path)),
                "lookalike path {path:?} must not be protected (component-match regression)"
            );
        }

        /// `/System/Library/Caches/...` is explicitly allowed — cleaning must
        /// be able to reach it even though `/System` is otherwise protected.
        #[test]
        fn prop_system_library_caches_never_protected(tail in sanitized_tail()) {
            let detector = JunkDetector::new();
            let path = format!("/System/Library/Caches/{tail}");
            prop_assert!(
                !detector.is_protected(Path::new(&path)),
                "/System/Library/Caches subtree must be reachable for cleaning"
            );
        }

        /// Detector invariant: if `is_protected` returns true, `detect_category`
        /// MUST return `None` — no protected path is ever classified as junk.
        #[test]
        fn prop_protected_never_classified_as_junk(
            idx in 0usize..ABS_PROTECTED_PREFIXES.len(),
            tail in sanitized_tail(),
        ) {
            let detector = JunkDetector::new();
            let prefix = ABS_PROTECTED_PREFIXES[idx];
            let path = PathBuf::from(format!("{prefix}/{tail}"));
            prop_assert!(detector.is_protected(&path));
            prop_assert_eq!(detector.detect_category(&path), None);
        }

        /// `is_vital_cache` must treat any file whose extension is a stateful
        /// database format as vital — regardless of the parent directory.
        #[test]
        fn prop_vital_extensions_always_detected(
            stem in sanitized_tail(),
            ext_idx in 0usize..VITAL_EXTENSIONS.len(),
        ) {
            let ext = VITAL_EXTENSIONS[ext_idx];
            // stem is guaranteed non-empty by the strategy
            let path = PathBuf::from(format!("/tmp/{stem}.{ext}"));
            prop_assert!(
                JunkDetector::is_vital_cache(&path),
                "file with vital extension {ext:?} must be detected as vital"
            );
        }

        /// `.lproj/Base.lproj` and `.lproj/en.lproj` are always non-junk, even
        /// when embedded in paths that otherwise look like localization waste.
        #[test]
        fn prop_base_and_en_lproj_never_junk(
            app_name in sanitized_tail(),
            file_name in sanitized_tail(),
            which in prop_oneof![Just("Base"), Just("en")],
        ) {
            let detector = JunkDetector::new();
            let path = PathBuf::from(format!(
                "/Applications/{app_name}.app/Contents/Resources/{which}.lproj/{file_name}"
            ));
            prop_assert_eq!(
                detector.detect_category(&path),
                None,
                "Base/en lproj must never be classified as junk"
            );
        }
    }

    // ────────────────────────────────────────────────────────────
    // CommandRunner DI — mock-backed unit tests
    // ────────────────────────────────────────────────────────────

    use crate::utils::command_runner::mock::MockRunner;
    use crate::utils::CommandOutput;

    #[test]
    fn is_xcode_build_active_true_on_first_match() {
        // `pgrep -x xcodebuild` returns a PID → first probe short-circuits,
        // no further runners invoked for the remaining process names.
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, args| prog == "pgrep" && args == ["-x", "xcodebuild"])
            .times(1)
            .named("pgrep -x xcodebuild → active")
            .returns_ok("12345\n");

        let detector = JunkDetector::with_runner(mock.clone());
        assert!(detector.is_xcode_build_active());
        mock.verify_all_consumed();
    }

    #[test]
    fn xcode_build_activity_probe_is_cached_for_the_scan() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, args| prog == "pgrep" && args == ["-x", "xcodebuild"])
            .times(1)
            .named("one xcode activity snapshot per detector")
            .returns_ok("12345\n");

        let detector = JunkDetector::with_runner(mock.clone());

        assert!(detector.is_xcode_build_active());
        assert!(detector.is_xcode_build_active());
        mock.verify_all_consumed();
    }

    #[test]
    fn is_xcode_build_active_false_when_all_probes_miss() {
        // All 4 XCODE_ACTIVE_PROCESSES return exit 1 with empty stdout.
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, _| prog == "pgrep")
            .times(XCODE_ACTIVE_PROCESSES.len())
            .named("pgrep × N → miss")
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                })
            });

        let detector = JunkDetector::with_runner(mock.clone());
        assert!(!detector.is_xcode_build_active());
        mock.verify_all_consumed();
    }

    #[test]
    fn is_xcode_build_active_fails_open_on_pgrep_missing() {
        // Fail-open semantics: if `pgrep` is unavailable, treat as "not active"
        // so DerivedData cleaning can still proceed.
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, _| prog == "pgrep")
            .times(XCODE_ACTIVE_PROCESSES.len())
            .returns(|_, _| {
                Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "pgrep missing",
                ))
            });

        let detector = JunkDetector::with_runner(mock.clone());
        assert!(!detector.is_xcode_build_active());
        mock.verify_all_consumed();
    }

    #[test]
    fn is_xcode_build_active_matches_second_process_name() {
        // First probe misses, second ("Xcode") hits — verify iteration order.
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, args| prog == "pgrep" && args == ["-x", "xcodebuild"])
            .times(1)
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                })
            });
        mock.expect(|prog, args| prog == "pgrep" && args == ["-x", "Xcode"])
            .times(1)
            .returns_ok("7654\n");

        let detector = JunkDetector::with_runner(mock.clone());
        assert!(detector.is_xcode_build_active());
        mock.verify_all_consumed();
    }

    #[test]
    fn is_xcode_build_active_false_on_empty_stdout_with_success_status() {
        // pgrep exits 0 but prints nothing → treat as miss (no PID).
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, _| prog == "pgrep")
            .times(XCODE_ACTIVE_PROCESSES.len())
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(0),
                    success: true,
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                })
            });

        let detector = JunkDetector::with_runner(mock.clone());
        assert!(!detector.is_xcode_build_active());
        mock.verify_all_consumed();
    }
}
