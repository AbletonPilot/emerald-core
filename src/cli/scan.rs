//! Scan commands — scan, smart-scan, large-files, old-files, downloads, similar-images.

use anyhow::Result;

use super::{
    mutation::{universal_transform_copy, PreparedCliCleanup},
    resolve_explicit_paths,
};

use emerald_core::{
    cleaner::CleanupFeature,
    ffi::{EmeraldEngine, FfiCleanupOptions, FfiFeature},
    mail::MailCleaner,
    models::ScanOptions,
    privacy::PrivacyCleaner,
    scanner::{
        downloads::DownloadCategory, DownloadsScanner, FindCriteria, InstallerScanner,
        LargeFileFinder, Scanner, SimilarImageScanner, UniversalBinaryScanner,
    },
    smart_scan::SmartScanner,
    trash::TrashCleaner,
    utils::{format_bytes, format_duration, PermissionStatus},
};

/// Scan command handler
pub(super) async fn cmd_scan(full: bool, find_duplicates: bool, json: bool) -> Result<()> {
    // Check permissions first
    let perms = PermissionStatus::check();
    if !perms.full_disk_access {
        println!("⚠️  Warning: Full Disk Access not granted. Some files may be inaccessible.");
        println!("   Run 'emerald-core permissions --grant' to fix this.\n");
    }

    let scanner = Scanner::new();
    let mail_cleaner = MailCleaner::new()?;
    let trash_cleaner = TrashCleaner::new();
    let privacy_cleaner = PrivacyCleaner::new()?;
    let options = ScanOptions::default();

    println!("🔍 Scanning for junk files...\n");

    let mut result = if full {
        scanner.full_scan(&options)?
    } else {
        scanner.quick_scan(&options)?
    };

    // Scan mail attachments. The mail module enforces a minimum size floor
    // (passing 0 errors out), so use the threshold rather than 0.
    let mail_attachments = mail_cleaner.scan_attachments(emerald_core::mail::MIN_SCAN_THRESHOLD)?;

    // Scan trash bins
    let trash_bins = trash_cleaner.scan_trash_bins()?;

    // Scan browser data
    let browser_data = privacy_cleaner.scan_browsers()?;

    // Find duplicates if requested
    if find_duplicates {
        println!("🔍 Scanning for duplicate files (this may take a while)...\n");
        let home = emerald_core::home_dir().unwrap_or_default();
        let paths = vec![home];
        let duplicates = scanner.find_duplicates(&paths, 1024 * 1024)?; // 1MB minimum
        result.duplicates = duplicates;
    }

    if json {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else {
        // Print summary
        println!("📊 Scan Results");
        println!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");
        println!("⏱️  Scan time: {}", format_duration(result.scan_duration));

        // Calculate totals
        let junk_size: u64 = result.junk_files.iter().map(|f| f.size).sum();
        let mail_size: u64 = mail_attachments.iter().map(|a| a.size).sum();
        let trash_size: u64 = trash_bins.iter().map(|t| t.size).sum();
        let browser_size: u64 = browser_data.iter().map(|b| b.total_size).sum();
        let total_recoverable = junk_size + mail_size + trash_size + browser_size;

        println!(
            "📁 Total items: {} files",
            result.junk_files.len() + mail_attachments.len()
        );
        println!();

        // Group by category with icon
        use std::collections::HashMap;
        use std::path::Path;

        type CategoryData = (usize, u64, Vec<(String, u64, usize)>);
        let mut by_category: HashMap<emerald_core::models::JunkCategory, CategoryData> =
            HashMap::new();

        // Group by category and track top items per category
        for file in &result.junk_files {
            let entry = by_category.entry(file.category).or_default();
            entry.0 += 1; // count
            entry.1 += file.size; // total size

            // Extract meaningful parent directory or component name
            let path = Path::new(&file.path);
            let path_str = file.path.to_string_lossy();

            let item_name = if path_str.contains("/Library/Caches/")
                || path_str.contains("/System/Library/Caches/")
            {
                // For cache files, get the app/component name (immediate subdirectory of Caches)
                let caches_pattern = if path_str.contains("/System/Library/Caches/") {
                    "/System/Library/Caches/"
                } else {
                    "/Library/Caches/"
                };
                if let Some(caches_idx) = path_str.find(caches_pattern) {
                    let after_caches = &path_str[caches_idx + caches_pattern.len()..];
                    after_caches
                        .split('/')
                        .next()
                        .unwrap_or("Unknown")
                        .to_string()
                } else {
                    "Unknown".to_string()
                }
            } else if path_str.contains("/var/folders/") && path_str.contains("/C/") {
                // For var/folders cache, extract the app bundle ID after /C/
                if let Some(c_idx) = path_str.find("/C/") {
                    let after_c = &path_str[c_idx + "/C/".len()..];
                    after_c.split('/').next().unwrap_or("Unknown").to_string()
                } else {
                    "Unknown".to_string()
                }
            } else if path_str.contains("/Library/Logs/") {
                // For log files, get the app/component name
                if let Some(logs_idx) = path_str.find("/Library/Logs/") {
                    let after_logs = &path_str[logs_idx + "/Library/Logs/".len()..];
                    after_logs
                        .split('/')
                        .next()
                        .unwrap_or("Unknown")
                        .to_string()
                } else {
                    "Unknown".to_string()
                }
            } else if path_str.contains("DerivedData") {
                "DerivedData".to_string()
            } else if path_str.contains("GoogleUpdater") {
                "Google Chrome Updater".to_string()
            } else if let Some(parent) = path.parent() {
                parent
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("Other")
                    .to_string()
            } else {
                "Other".to_string()
            };

            // Add to items list
            entry.2.push((item_name, file.size, 1));
        }

        // Consolidate and sort items within each category
        for (_count, _total_size, items) in by_category.values_mut() {
            let mut item_map: HashMap<String, (u64, usize)> = HashMap::new();
            for (name, size, count) in items.iter() {
                let entry = item_map.entry(name.clone()).or_default();
                entry.0 += size;
                entry.1 += count;
            }

            let mut sorted_items: Vec<_> = item_map
                .into_iter()
                .map(|(name, (size, count))| (name, size, count))
                .collect();
            sorted_items.sort_by_key(|b| std::cmp::Reverse(b.1)); // Sort by size
            *items = sorted_items.into_iter().take(10).collect(); // Keep top 10
        }

        // Sort categories by size (largest first)
        let mut categories: Vec<_> = by_category.iter().collect();
        categories.sort_by_key(|b| std::cmp::Reverse(b.1 .1));

        println!("\n📦 System Junk Details:");
        println!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");
        for (category, (count, size, items)) in &categories {
            println!("\n   {} {}", category.icon(), category.display_name());
            println!("   {} files • {}", count, format_bytes(*size));
            println!("   💡 {}", category.description());

            // Show top items if there are any
            if !items.is_empty() && items.len() > 1 {
                println!("   ┌─ Top items:");
                for (i, (name, item_size, item_count)) in items.iter().take(5).enumerate() {
                    let prefix = if i == items.len() - 1 || i == 4 {
                        "   └─"
                    } else {
                        "   ├─"
                    };
                    println!(
                        "{}  {} ({} files, {})",
                        prefix,
                        name,
                        item_count,
                        format_bytes(*item_size)
                    );
                }
            }
        }

        // Mail Attachments section
        if !mail_attachments.is_empty() {
            println!("\n   📧 Mail Attachments");
            println!(
                "   {} attachments • {}",
                mail_attachments.len(),
                format_bytes(mail_size)
            );
            println!("   💡 Large email attachments");
            if mail_attachments.len() <= 5 {
                println!("   ┌─ Items:");
                for (i, attachment) in mail_attachments.iter().enumerate() {
                    let prefix = if i == mail_attachments.len() - 1 {
                        "   └─"
                    } else {
                        "   ├─"
                    };
                    let filename = attachment
                        .path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy();
                    println!(
                        "{}  {} ({})",
                        prefix,
                        filename,
                        format_bytes(attachment.size)
                    );
                }
            }
        }

        // Trash Bins section
        if !trash_bins.is_empty() {
            println!("\n   🗑️  Trash Bins");
            println!(
                "   {} bins • {}",
                trash_bins.len(),
                format_bytes(trash_size)
            );
            println!("   💡 Files waiting to be permanently deleted");
            if trash_bins.len() <= 5 {
                println!("   ┌─ Bins:");
                for (i, bin) in trash_bins.iter().enumerate() {
                    let prefix = if i == trash_bins.len() - 1 {
                        "   └─"
                    } else {
                        "   ├─"
                    };
                    println!(
                        "{}  {} ({} items, {})",
                        prefix,
                        bin.path.display(),
                        bin.file_count,
                        format_bytes(bin.size)
                    );
                }
            }
        }

        // Browser Data section
        if !browser_data.is_empty() {
            println!("\n   🌐 Browser Data");
            println!(
                "   {} browsers • {}",
                browser_data.len(),
                format_bytes(browser_size)
            );
            println!("   💡 Browser history, cookies, and cache");
            if browser_data.len() <= 5 {
                println!("   ┌─ Browsers:");
                for (i, browser) in browser_data.iter().enumerate() {
                    let prefix = if i == browser_data.len() - 1 {
                        "   └─"
                    } else {
                        "   ├─"
                    };
                    println!(
                        "{}  {} ({})",
                        prefix,
                        browser.browser.name(),
                        format_bytes(browser.total_size)
                    );
                }
            }
        }

        println!(
            "\n💾 Total recoverable space: {}",
            format_bytes(total_recoverable)
        );
        println!("\nRun 'emerald-core clean' to remove these files.");
    }

    Ok(())
}

/// Large files command handler
pub(super) async fn cmd_large_files(min_size: u64, min_age: u64, max_results: usize) -> Result<()> {
    let finder = LargeFileFinder::new();
    let home = emerald_core::home_dir().unwrap_or_default();
    let paths = vec![home];

    let criteria = FindCriteria {
        min_size: min_size.saturating_mul(1024).saturating_mul(1024), // Convert MB to bytes
        min_age_days: min_age,
        max_results,
    };

    println!("🔍 Searching for large & old files...");
    println!("   Min size: {min_size}MB, Min age: {min_age} days\n");

    let files = finder.find_large_and_old(&paths, criteria)?;

    if files.is_empty() {
        println!("No large & old files found matching criteria.");
    } else {
        let total_size = LargeFileFinder::calculate_total_size(&files);
        println!(
            "Found {} files ({}):\n",
            files.len(),
            format_bytes(total_size)
        );

        for file in files {
            println!("  • {}", file.path.display());
            println!(
                "    Size: {}, Age: {} days",
                format_bytes(file.size),
                file.age_days
            );
            println!();
        }
    }

    Ok(())
}

/// Old files command handler
pub(super) async fn cmd_old_files(
    min_age: u64,
    min_size_mb: u64,
    sort: String,
    max_results: usize,
    json: bool,
) -> Result<()> {
    let finder = LargeFileFinder::new();
    let home = emerald_core::home_dir().unwrap_or_default();
    let paths = vec![home];
    let min_size_bytes = min_size_mb.saturating_mul(1024).saturating_mul(1024);

    if !json {
        println!("📂 Searching for old unused files...");
        println!(
            "   Not accessed for: {} days ({}+ years)",
            min_age,
            min_age / emerald_core::DAYS_PER_YEAR
        );
        if min_size_mb > 0 {
            println!("   Minimum size: {min_size_mb}MB");
        }
        println!();
    }

    // Size filtering happens inside the scan (before truncation), so large old
    // files are never crowded out of the window by tiny ancient files.
    let mut files = finder.find_old_files(&paths, min_age, min_size_bytes, max_results * 10)?;

    // Sort
    match sort.as_str() {
        "size" => files.sort_by_key(|b| std::cmp::Reverse(b.size)),
        _ => files.sort_by_key(|b| std::cmp::Reverse(b.age_days)), // oldest first
    }

    files.truncate(max_results);

    if json {
        let output = serde_json::json!({
            "old_files": files.iter().map(|f| {
                serde_json::json!({
                    "path": f.path.display().to_string(),
                    "size": f.size,
                    "size_formatted": format_bytes(f.size),
                    "age_days": f.age_days,
                    "age_years": format!("{:.1}", f.age_days as f64 / 365.0),
                })
            }).collect::<Vec<_>>(),
            "total_count": files.len(),
            "total_size": LargeFileFinder::calculate_total_size(&files),
            "total_size_formatted": format_bytes(LargeFileFinder::calculate_total_size(&files)),
        });
        println!("{}", serde_json::to_string_pretty(&output)?);
        return Ok(());
    }

    if files.is_empty() {
        println!("✅ No old unused files found matching criteria.");
    } else {
        let total_size = LargeFileFinder::calculate_total_size(&files);
        println!(
            "Found {} old files ({} recoverable):\n",
            files.len(),
            format_bytes(total_size)
        );

        for (i, file) in files.iter().enumerate() {
            let years = file.age_days as f64 / 365.0;
            let age_str = if years >= 20.0 {
                // An access time older than ~20 years almost always means the
                // timestamp was never set (e.g. build tools that zero atime),
                // not a genuinely 1970s file — don't print a bogus "52.6 years".
                "20+ years (timestamp unreliable)".to_string()
            } else if years >= 1.0 {
                format!("{years:.1} years")
            } else {
                format!("{} days", file.age_days)
            };
            println!("  {}. {}", i + 1, file.path.display());
            println!(
                "     Size: {}  |  Last accessed: {} ago",
                format_bytes(file.size),
                age_str
            );
        }

        println!("\n💡 Tip: Use 'emerald-core clean' to remove selected files.");
        println!("   Or use 'emerald-core old-files --sort size' to sort by size.");
    }

    Ok(())
}

/// Downloads cleanup command handler
pub(super) fn cmd_downloads(old_days: u64, json: bool) -> Result<()> {
    let scanner = DownloadsScanner::new().with_old_threshold(old_days);

    if !json {
        println!("📥 Scanning ~/Downloads for cleanup...\n");
    }

    let result = scanner.scan()?;

    if json {
        let output = serde_json::json!({
            "items": result.items.iter().map(|i| {
                serde_json::json!({
                    "path": i.path.display().to_string(),
                    "size": i.size,
                    "size_formatted": format_bytes(i.size),
                    "category": i.category.display_name(),
                    "age_days": i.age_days,
                    "reason": i.reason,
                })
            }).collect::<Vec<_>>(),
            "total_size": result.total_size,
            "total_size_formatted": format_bytes(result.total_size),
            "installers_size": result.installers_size,
            "archives_size": result.archives_size,
            "incomplete_size": result.incomplete_size,
            "duplicates_size": result.duplicates_size,
            "old_size": result.old_size,
            "items_by_category": result.items_by_category,
        });
        println!("{}", serde_json::to_string_pretty(&output)?);
        return Ok(());
    }

    if result.items.is_empty() {
        println!("✅ Downloads folder is clean — nothing to remove.");
        return Ok(());
    }

    println!(
        "Found {} items ({}) for cleanup:\n",
        result.items.len(),
        format_bytes(result.total_size),
    );

    // Group by category for display
    let categories = [
        (
            "⚠️  Incomplete Downloads",
            DownloadCategory::Incomplete,
            result.incomplete_size,
        ),
        (
            "📦 Installers",
            DownloadCategory::Installer,
            result.installers_size,
        ),
        (
            "🗜️  Archives (extracted nearby)",
            DownloadCategory::ArchiveRemnant,
            result.archives_size,
        ),
        (
            "📋 Duplicate Downloads",
            DownloadCategory::DuplicateDownload,
            result.duplicates_size,
        ),
        (
            "🕰️  Old Downloads",
            DownloadCategory::OldDownload,
            result.old_size,
        ),
    ];

    for (label, cat, cat_size) in &categories {
        let cat_items: Vec<_> = result.items.iter().filter(|i| i.category == *cat).collect();
        if cat_items.is_empty() {
            continue;
        }
        println!(
            "  {} — {} items ({})",
            label,
            cat_items.len(),
            format_bytes(*cat_size)
        );
        for item in &cat_items {
            let name = item.path.file_name().unwrap_or_default().to_string_lossy();
            println!(
                "    • {} ({}{})",
                name,
                format_bytes(item.size),
                if item.age_days > 0 {
                    format!(", {} days old", item.age_days)
                } else {
                    String::new()
                }
            );
        }
        println!();
    }

    println!("💡 Tip: Review and delete with 'emerald-core clean'.");
    Ok(())
}

/// Screenshots cleanup command handler — scan only by default; `--clean` uses
/// recoverable Trash for an explicit reviewed selection.
pub(super) fn cmd_screenshots(
    clean: bool,
    selected: Vec<String>,
    dry_run: bool,
    json: bool,
) -> Result<()> {
    let engine = EmeraldEngine::new();

    if !json {
        println!("📸 Scanning for screenshots (Desktop + capture location)...\n");
    }

    let result = engine.scan_screenshots()?;

    if json {
        let value = serde_json::json!({
            "items": result.items.iter().map(|item| serde_json::json!({
                "path": item.path,
                "size": item.size,
                "age_days": item.age_days,
            })).collect::<Vec<_>>(),
            "total_size": result.total_size,
        });
        println!("{}", serde_json::to_string_pretty(&value)?);
        return Ok(());
    }

    if result.items.is_empty() {
        println!("✨ No screenshots found.");
        return Ok(());
    }

    println!(
        "Found {} screenshot(s) ({}):\n",
        result.items.len(),
        format_bytes(result.total_size)
    );
    for (index, item) in result.items.iter().enumerate() {
        let name = std::path::Path::new(&item.path)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let age = if item.age_days > 0 {
            format!(", {} days old", item.age_days)
        } else {
            String::new()
        };
        println!(
            "  {}. {} ({}{})\n     {}",
            index + 1,
            name,
            format_bytes(item.size),
            age,
            item.path
        );
    }

    if clean || dry_run {
        println!();
        let selected_paths = resolve_reviewed_screenshot_paths(&result.items, &selected)?;
        let outcome = engine.cleanup(
            selected_paths,
            FfiCleanupOptions {
                use_trash: true,
                secure_delete: false,
                force: false,
                dry_run,
            },
            FfiFeature::ScreenshotsClean,
        )?;
        if dry_run {
            println!(
                "🔍 Dry run: would move {} to Trash ({} item(s))",
                format_bytes(outcome.bytes_freed),
                outcome.planned_files
            );
        } else {
            println!(
                "🗑️  Moved {} to Trash ({} item(s)); disk space has not been reclaimed",
                format_bytes(outcome.logical_bytes_removed),
                outcome.files_deleted
            );
        }
        if !outcome.errors.is_empty() {
            println!("\n⚠️  {} item(s) could not be moved:", outcome.errors.len());
            for err in &outcome.errors {
                println!("    • {err}");
            }
        }
    } else {
        println!(
            "\n💡 Review the numbered list, then use --clean --select <PATH_OR_INDEX> (repeat --select for more), or --dry-run with the same selection."
        );
    }

    Ok(())
}

fn resolve_reviewed_screenshot_paths(
    items: &[emerald_core::ffi::FfiScreenshotItem],
    selectors: &[String],
) -> Result<Vec<String>> {
    let paths = items
        .iter()
        .map(|item| item.path.clone())
        .collect::<Vec<_>>();
    resolve_explicit_paths(&paths, selectors)
}

/// Installers cleanup command handler — detect installers whose app is already
/// installed. Scan only by default; `--clean` permanently removes only the
/// scanner-proven matched set.
pub(super) fn cmd_installers(clean: bool, all: bool, dry_run: bool, json: bool) -> Result<()> {
    let scanner = InstallerScanner::new();

    if !json {
        println!("📦 Scanning ~/Downloads for redundant installers...\n");
    }

    let result = scanner.scan()?;

    if json {
        println!("{}", serde_json::to_string_pretty(&result)?);
        return Ok(());
    }

    if result.items.is_empty() {
        println!("✨ No installer files found in Downloads.");
        return Ok(());
    }

    let installed = result
        .items
        .iter()
        .filter(|i| i.is_already_installed())
        .count();
    println!(
        "Found {} installer(s); {} for already-installed apps ({} reclaimable):\n",
        result.items.len(),
        installed,
        format_bytes(result.reclaimable_size)
    );
    for item in &result.items {
        let name = item.path.file_name().unwrap_or_default().to_string_lossy();
        let tag = match &item.matched_app {
            Some(app) => format!("✓ {app} installed"),
            None => "— app not found".to_string(),
        };
        println!("  • {} ({}, {})", name, format_bytes(item.size), tag);
    }

    if clean || dry_run {
        // Unmatched installers never gain permanent-delete authority. `--all`
        // remains accepted for compatibility, but does not bypass that proof.
        let targets: Vec<_> = result
            .items
            .iter()
            .filter(|i| i.is_already_installed())
            .cloned()
            .collect();
        if targets.is_empty() {
            println!("\n💡 Nothing matched an installed app; no installer was selected.");
            return Ok(());
        }
        if all && targets.len() != result.items.len() {
            println!("⚠️  Unmatched installers remain protected even with --all.");
        }
        println!();
        let candidates = targets
            .iter()
            .map(|item| (item.path.clone(), item.size))
            .collect();
        let mut prepared =
            PreparedCliCleanup::prepare(CleanupFeature::Installers, candidates, dry_run)?;
        println!("Action: {}", prepared.action_label());
        let outcome = prepared.execute()?;
        if dry_run {
            println!(
                "🔍 Dry run: would permanently remove {} ({} item(s))",
                format_bytes(outcome.bytes_freed),
                outcome.planned_files
            );
        } else {
            println!(
                "🗑️  Permanently removed {} ({} item(s))",
                format_bytes(outcome.logical_bytes_removed),
                outcome.files_deleted
            );
        }
        if !outcome.errors.is_empty() {
            println!(
                "\n⚠️  {} item(s) could not be removed:",
                outcome.errors.len()
            );
            for err in &outcome.errors {
                println!("    • {err}");
            }
        }
    } else {
        println!("\n💡 Run with --clean to permanently remove already-installed installers, or --dry-run to preview. Unmatched installers remain protected.");
    }

    Ok(())
}

/// Universal-binary cleanup handler — detect fat app binaries carrying a dead
/// foreign-architecture slice. Scan only by default; `--dry-run` previews the
/// thinning, `--apply` transactionally replaces the original only after the
/// transformed binary has been verified.
pub(super) fn cmd_universal_binaries(apply: bool, dry_run: bool, json: bool) -> Result<()> {
    let scanner = UniversalBinaryScanner::new();

    if !json {
        println!("🔍 Scanning applications for universal binaries...\n");
    }

    let result = scanner.scan();

    if json {
        println!("{}", serde_json::to_string_pretty(&result)?);
        return Ok(());
    }

    if result.binaries.is_empty() {
        println!("✨ No thinnable universal binaries found.");
        return Ok(());
    }

    println!(
        "Found {} universal binary(ies); {} reclaimable:\n",
        result.binaries.len(),
        format_bytes(result.total_reclaimable)
    );
    for b in &result.binaries {
        let note = if b.thinnable {
            String::new()
        } else {
            " [hardened runtime — will be skipped]".to_string()
        };
        println!(
            "  • {} — {} reclaimable (has: {}; would remove: {}){}",
            b.app_name,
            format_bytes(b.reclaimable),
            b.archs.join(", "),
            b.removable_archs.join(", "),
            note
        );
    }

    if apply || dry_run {
        // Safety: only a bare `--apply` mutates; `--dry-run` (alone or with
        // `--apply`) just previews.
        let effective_dry = dry_run || !apply;
        println!();
        println!("Action: {}", universal_transform_copy(effective_dry));
        let outcome = scanner.thin(&result.binaries, effective_dry);
        if effective_dry {
            println!(
                "🔍 Dry run: would reclaim {} across {} binary(ies)",
                format_bytes(outcome.bytes_reclaimed),
                outcome.thinned
            );
        } else {
            println!(
                "✂️  Thinned {} binary(ies), reclaiming {} — each original was transactionally replaced after verification",
                outcome.thinned,
                format_bytes(outcome.bytes_reclaimed)
            );
        }
        if !outcome.errors.is_empty() {
            println!(
                "\n⚠️  {} binary(ies) could not be thinned:",
                outcome.errors.len()
            );
            for err in &outcome.errors {
                println!("    • {err}");
            }
        }
    } else {
        println!("\n💡 Run with --dry-run to preview, or --apply to transactionally transform verified binaries.");
    }

    Ok(())
}

/// Smart scan command handler
pub(super) async fn cmd_smart_scan(json: bool) -> Result<()> {
    // Check permissions first
    let perms = PermissionStatus::check();
    if !perms.full_disk_access {
        println!("⚠️  Warning: Full Disk Access not granted.");
        println!("   Some data may be inaccessible. Results may be incomplete.");
        println!("   Run 'emerald-core permissions --grant' to fix this.\n");
    }

    let scanner = SmartScanner::new();

    println!("🎯 Running Smart Care (5-Axis Scan)...\n");
    println!("This comprehensive scan includes:");
    println!("  ✅ Cleanup:      System junk, Mail, Trash, Browser data");
    println!("  ✅ Protection:   Malware & threat detection");
    println!("  ✅ Performance:  System optimization diagnosis");
    println!("  ✅ Applications: Installed app inventory & outdated detection");
    println!("  ✅ My Clutter:   Duplicates, Large files, Old files, Similar images");
    println!();

    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let result = scanner.smart_scan(cancel, None).await?;

    if json {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else {
        println!("\n📊 Smart Scan Results:\n");
        println!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");

        println!("\n🗑️  System Junk:");
        println!("   Files: {}", result.junk_files.junk_files.len());
        println!(
            "   Size: {}",
            format_bytes(result.junk_files.total_recoverable_space)
        );

        println!("\n📧 Mail Attachments:");
        println!("   Count: {}", result.mail_attachments.len());
        let mail_size: u64 = result.mail_attachments.iter().map(|a| a.size).sum();
        println!("   Size: {}", format_bytes(mail_size));

        println!("\n🗑️  Trash Bins:");
        println!("   Bins: {}", result.trash_bins.len());
        let trash_size: u64 = result.trash_bins.iter().map(|t| t.size).sum();
        println!("   Size: {}", format_bytes(trash_size));

        println!("\n🌐 Browser Data:");
        println!("   Browsers: {}", result.browser_data.len());
        let browser_size: u64 = result.browser_data.iter().map(|b| b.total_size).sum();
        println!("   Size: {}", format_bytes(browser_size));

        println!("\n🛡️  Protection:");
        match &result.protection.status {
            emerald_core::models::protection::ProtectionStatus::Clean => {
                println!("   ✅ No threats detected");
            }
            emerald_core::models::protection::ProtectionStatus::ThreatsFound(count) => {
                println!("   🔴 {count} threat(s) detected!");
                for threat in &result.protection.threats {
                    let icon = match threat.severity {
                        emerald_core::models::protection::ThreatSeverity::Critical => "🔴",
                        emerald_core::models::protection::ThreatSeverity::High => "🟠",
                        emerald_core::models::protection::ThreatSeverity::Medium => "🟡",
                        emerald_core::models::protection::ThreatSeverity::Low => "🟢",
                    };
                    println!("   {} {} — {:?}", icon, threat.threat_name, threat.category);
                    println!("      Path: {}", threat.path.display());
                }
            }
            emerald_core::models::protection::ProtectionStatus::ScanIncomplete(reason) => {
                println!("   ⚠️  Scan incomplete: {reason}");
            }
        }
        println!("   Files scanned: {}", result.protection.files_scanned);
        println!("   Scan time: {:?}", result.protection.scan_duration);

        println!("\n⚡ Speed Optimization:");
        println!("   Score: {}/100", result.speed_diagnosis.overall_score);
        println!(
            "   Memory: {:.0}% used",
            result.speed_diagnosis.memory_usage_percent
        );
        println!(
            "   Disk:   {:.0}% used",
            result.speed_diagnosis.disk_usage_percent
        );
        if result.speed_diagnosis.recommendations.is_empty() {
            println!("   ✅ No issues found — system is running well!");
        } else {
            println!("   Recommendations:");
            for rec in &result.speed_diagnosis.recommendations {
                let icon = match rec.priority {
                    emerald_core::speed::RecommendationPriority::Critical => "🔴",
                    emerald_core::speed::RecommendationPriority::High => "🟠",
                    emerald_core::speed::RecommendationPriority::Medium => "🟡",
                    emerald_core::speed::RecommendationPriority::Low => "🟢",
                };
                println!("   {} [{}] {}", icon, rec.priority, rec.task);
                println!("      Reason: {}", rec.reason);
                println!("      Improvement: {}", rec.estimated_improvement);
            }
        }

        // ── Axis 4: Applications ──
        println!("\n📱 Applications:");
        println!("   Installed: {} apps", result.applications.total_count);
        println!(
            "   Total size: {}",
            format_bytes(result.applications.total_size)
        );
        if result.applications.outdated_apps.is_empty() {
            println!("   ✅ All apps appear up to date");
        } else {
            println!(
                "   ⚠️  {} app(s) may be outdated (>1 year since last update):",
                result.applications.outdated_apps.len()
            );
            for app in result.applications.outdated_apps.iter().take(10) {
                let ver = app.version.as_deref().unwrap_or("unknown");
                println!(
                    "   📦 {} v{} — {} days since update",
                    app.name, ver, app.age_days
                );
            }
            if result.applications.outdated_apps.len() > 10 {
                println!(
                    "   ... and {} more",
                    result.applications.outdated_apps.len() - 10
                );
            }
        }
        if result.applications.updatable_count > 0 {
            println!(
                "   🔄 {} app(s) have updates available",
                result.applications.updatable_count
            );
            println!("      Run `emerald-core updates` for details.");
        }

        // ── Axis 5: My Clutter ──
        println!("\n📂 My Clutter:");
        if result.my_clutter.duplicate_groups.is_empty() {
            println!("   🔄 Duplicates: None found");
        } else {
            let dup_files: usize = result
                .my_clutter
                .duplicate_groups
                .iter()
                .map(|g| g.len() - 1)
                .sum();
            println!(
                "   🔄 Duplicates: {} groups ({} redundant files, {} wasted)",
                result.my_clutter.duplicate_groups.len(),
                dup_files,
                format_bytes(result.my_clutter.duplicate_wasted)
            );
        }
        println!(
            "   📦 Large files (>100 MB): {}",
            result.my_clutter.large_files.len()
        );
        for lf in result.my_clutter.large_files.iter().take(5) {
            println!("      {} — {}", lf.path.display(), format_bytes(lf.size));
        }
        if result.my_clutter.large_files.len() > 5 {
            println!(
                "      ... and {} more",
                result.my_clutter.large_files.len() - 5
            );
        }
        println!(
            "   📅 Old files (>1 year): {}",
            result.my_clutter.old_files.len()
        );
        for of in result.my_clutter.old_files.iter().take(5) {
            println!(
                "      {} — {} ({} days)",
                of.path.display(),
                format_bytes(of.size),
                of.age_days
            );
        }
        if result.my_clutter.old_files.len() > 5 {
            println!(
                "      ... and {} more",
                result.my_clutter.old_files.len() - 5
            );
        }
        if result.my_clutter.similar_image_groups.is_empty() {
            println!("   🖼️  Similar images: None found");
        } else {
            let sim_count: usize = result
                .my_clutter
                .similar_image_groups
                .iter()
                .map(|g| g.images.len())
                .sum();
            println!(
                "   🖼️  Similar images: {} groups ({} images, {} recoverable)",
                result.my_clutter.similar_image_groups.len(),
                sim_count,
                format_bytes(result.my_clutter.similar_images_wasted)
            );
        }
        if !result.my_clutter.downloads_items.is_empty() {
            println!(
                "   📥 Downloads cleanup: {} items ({})",
                result.my_clutter.downloads_items.len(),
                format_bytes(result.my_clutter.downloads_size)
            );
        }
        println!(
            "   Total clutter: {}",
            format_bytes(result.my_clutter.total_clutter_size)
        );

        println!("\n━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");
        println!(
            "\n💎 Total Recoverable: {}",
            format_bytes(result.total_recoverable)
        );
        println!("⏱️  Scan Time: {}ms", result.scan_duration_ms);

        // Show warnings if any axis failed gracefully
        if !result.warnings.is_empty() {
            println!("\n⚠️  Warnings ({}):", result.warnings.len());
            for w in &result.warnings {
                println!("   • {w}");
            }
            println!("   Results above may be incomplete.");
        }
    }

    Ok(())
}

/// Similar Images command handler
pub(super) fn cmd_similar_images(
    path: Option<String>,
    threshold: u32,
    min_size_kb: u64,
    json: bool,
) -> Result<()> {
    use emerald_core::scanner::similar_images::SimilarImageConfig;

    let scan_path = match path {
        Some(p) => std::path::PathBuf::from(p),
        None => emerald_core::home_dir()
            .unwrap_or_default()
            .join("Pictures"),
    };

    if !scan_path.exists() {
        println!("❌ Path does not exist: {}", scan_path.display());
        return Ok(());
    }

    println!(
        "🖼️  Scanning for similar images in: {}",
        scan_path.display()
    );
    println!("   Threshold: {threshold} (0=identical, 64=max difference)");
    println!();

    let config = SimilarImageConfig {
        threshold,
        min_size: min_size_kb * 1024,
        ..SimilarImageConfig::default()
    };
    let scanner = SimilarImageScanner::new(config);
    let result = scanner.scan(&[scan_path])?;

    if json {
        println!("{}", serde_json::to_string_pretty(&result)?);
        return Ok(());
    }

    // Summary
    println!("📊 Similar Images Scan Results");
    println!("{}", "━".repeat(60));
    println!("  📸 Images scanned:      {}", result.total_images_scanned);
    println!("  🔗 Similar groups:      {}", result.total_groups);
    println!("  🖼️  Similar images:      {}", result.total_similar_images);
    println!(
        "  💾 Recoverable space:   {}",
        format_bytes(result.total_recoverable_size)
    );
    println!("  ⏱️  Scan time:           {}ms", result.scan_duration_ms);

    if result.groups.is_empty() {
        println!("\n✅ No similar images found.");
        return Ok(());
    }

    // Show groups (top 20)
    println!("\n🔗 Similar Image Groups (showing up to 20):");
    println!("{}", "─".repeat(60));

    for (i, group) in result.groups.iter().take(20).enumerate() {
        println!(
            "\n  Group {} — {} images, recoverable: {}",
            i + 1,
            group.images.len(),
            format_bytes(group.recoverable_size),
        );

        for (j, img) in group.images.iter().enumerate() {
            let marker = if j == 0 { "★" } else { " " };
            println!(
                "    {} {} ({}×{}, {})",
                marker,
                img.path.display(),
                img.width,
                img.height,
                format_bytes(img.size),
            );
        }
    }

    if result.groups.len() > 20 {
        println!(
            "\n  ... and {} more groups (use --json for full output)",
            result.groups.len() - 20
        );
    }

    println!("\n💡 Tip: ★ marks the highest-resolution image in each group (recommended to keep).");

    Ok(())
}

#[cfg(test)]
mod reviewed_cleanup_tests {
    use super::resolve_reviewed_screenshot_paths;
    use emerald_core::ffi::FfiScreenshotItem;

    #[test]
    fn screenshots_cli_has_no_raw_scanner_mutation_authority() {
        let source = include_str!("scan.rs");
        let handler = source
            .split("pub(super) fn cmd_screenshots")
            .nth(1)
            .unwrap()
            .split("/// Installers cleanup command handler")
            .next()
            .unwrap();
        assert!(handler.contains("EmeraldEngine::new"));
        assert!(handler.contains("scan_screenshots"));
        assert!(handler.contains("FfiFeature::ScreenshotsClean"));
        assert!(handler.contains("use_trash: true"));
        assert!(!handler.contains("Permanently removed"));
        assert!(!handler.contains("ScreenshotsScanner"));
        assert!(!handler.contains("scanner.clean"));
    }

    #[test]
    fn reviewed_selection_screenshots_requires_explicit_items_and_returns_only_the_subset() {
        let items = vec![
            FfiScreenshotItem {
                path: "/tmp/first.png".into(),
                size: 1,
                age_days: 90,
            },
            FfiScreenshotItem {
                path: "/tmp/second.png".into(),
                size: 2,
                age_days: 1,
            },
        ];

        let error = resolve_reviewed_screenshot_paths(&items, &[]).unwrap_err();
        assert!(error.to_string().contains("--select"));
        assert_eq!(
            resolve_reviewed_screenshot_paths(
                &items,
                &["2".into(), "/tmp/first.png".into(), "2".into()],
            )
            .unwrap(),
            vec!["/tmp/second.png", "/tmp/first.png"]
        );
    }
}
