//! Cleanup commands — clean, privacy, mail, trash, photo-junk, music-junk,
//! dev-junk.

use anyhow::Result;
use std::collections::BTreeSet;

use super::mutation::PreparedCliCleanup;

use emerald_core::{
    cleaner::{
        resolve_cleanup_mode, Cleaner, CleanupFeature, CleanupPlan, DeletionMode, MutationScope,
    },
    ffi::{EmeraldEngine, FfiCleanupOptions, FfiFeature, FfiIosBackup},
    mail::MailCleaner,
    models::{CleanupOptions, ScanOptions},
    privacy::{Browser, BrowserData, PrivacyCleaner},
    scanner::{
        BrokenPreferencesScanner, DevJunkScanner, MusicJunkScanner, PhotoJunkScanner,
        PrivacyTraceItem, PrivacyTracesScanner, Scanner,
    },
    trash::{TrashBin, TrashCleaner},
    utils::{calculate_dir_size, format_bytes, format_duration, PermissionStatus},
};

/// Clean command handler
pub(super) async fn cmd_clean(
    selected_mode: Option<DeletionMode>,
    force: bool,
    dry_run: bool,
) -> Result<()> {
    let feature = CleanupFeature::SystemJunk;
    // Resolve an alternative before scanning or preparing a mutation plan.
    let mode = resolve_cleanup_mode(feature, selected_mode)?;
    let scanner = Scanner::new();
    let cleaner = Cleaner::new();
    let options = ScanOptions::default();

    println!("🔍 Scanning for junk files...\n");
    let scan_result = scanner.quick_scan(&options)?;

    let mut cleanup_options = CleanupOptions::for_mode(mode)?;
    cleanup_options.force = force;
    cleanup_options.dry_run = dry_run;

    if dry_run {
        println!("🔍 Dry run mode - no files will be deleted\n");
    }

    let roots: BTreeSet<_> = scan_result
        .junk_files
        .iter()
        .filter_map(|file| file.path.parent().map(std::path::Path::to_path_buf))
        .collect();
    let scope = if roots.is_empty() {
        MutationScope::empty()
    } else {
        MutationScope::confined_to_any(roots)?
    };
    // Capture the exact device/inode/type/size/mtime set before showing the
    // confirmation. Execution consumes this same plan after the user answers.
    let plan = cleaner.prepare_cleanup(&scan_result.junk_files, &cleanup_options, scope)?;
    let preview = cleaner.preview_plan(&plan);

    println!("📊 Cleanup Preview");
    println!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");
    println!("📁 Files to clean: {}", preview.planned_files);
    println!("💾 Space to free: {}", format_bytes(preview.bytes_freed));
    println!("🗑️  Action: {}", confirmation_action(&plan));

    if dry_run {
        println!("\n✅ Dry run complete. No files were deleted.");
        return Ok(());
    }

    if !force {
        println!("\n⚠️  Confirm action: {}", confirmation_action(&plan));
        print!("Continue with this exact operation? [y/N]: ");
        use std::io::{self, Write};
        io::stdout().flush()?;

        let mut input = String::new();
        io::stdin().read_line(&mut input)?;

        if !input.trim().eq_ignore_ascii_case("y") {
            println!("Cancelled.");
            return Ok(());
        }
    }

    println!("\n🧹 Cleaning...\n");
    let result = cleaner.execute_cleanup(plan)?;

    println!("✅ Cleanup Complete");
    println!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");
    println!("📁 Files deleted: {}", result.files_deleted);
    println!("💾 Space freed: {}", format_bytes(result.bytes_freed));
    println!("⏱️  Time taken: {}", format_duration(result.duration));

    if !result.errors.is_empty() {
        println!("\n⚠️  {} errors occurred:", result.errors.len());
        for error in result.errors.iter().take(5) {
            println!("   - {error}");
        }
    }

    Ok(())
}

fn confirmation_action(plan: &CleanupPlan) -> &'static str {
    plan.mode().action_label()
}

/// Privacy command handler
pub(super) async fn cmd_privacy(list: bool, browser: Option<String>, all: bool) -> Result<()> {
    // Check permissions first
    let perms = PermissionStatus::check();
    if !perms.full_disk_access {
        println!("⚠️  Warning: Full Disk Access not granted.");
        println!("   Some browser data may be inaccessible.");
        println!("   Run 'emerald-core permissions --grant' to fix this.\n");
    }

    let cleaner = PrivacyCleaner::new()?;

    if list {
        println!("🔍 Scanning for browsers...\n");
        let browsers = cleaner.scan_browsers()?;

        if browsers.is_empty() {
            println!("No supported browsers found.");
        } else {
            println!("Found {} browser(s):\n", browsers.len());
            for browser_data in browsers {
                println!("  • {}", browser_data.browser.name());
                println!("    Total size: {}", format_bytes(browser_data.total_size));
                println!();
            }
        }
        return Ok(());
    }

    let selected = if all {
        cleaner.scan_browsers()?
    } else if let Some(browser_name) = browser {
        vec![cleaner.scan_browser(parse_browser(&browser_name)?)?]
    } else {
        println!("❌ Please specify a browser name, use --all, or use --list");
        return Ok(());
    };

    if selected.is_empty() {
        println!("No supported browser data found.");
        return Ok(());
    }
    ensure_browsers_stopped(&cleaner, &selected)?;

    let candidates = browser_cleanup_candidates(&selected);
    if candidates.is_empty() {
        println!("No browser data paths to clean.");
        return Ok(());
    }
    let browser_count = selected.len();
    let mut prepared =
        PreparedCliCleanup::prepare(CleanupFeature::BrowserPrivacy, candidates, false)?;
    let preview = prepared.preview()?;
    println!(
        "⚠️  {} {} browser data path(s) across {} browser(s) ({}). This cannot be undone. Continue? [y/N]",
        prepared.action_label(),
        preview.planned_files,
        browser_count,
        format_bytes(preview.bytes_freed)
    );
    use std::io::Write;
    std::io::stdout().flush()?;

    let mut input = String::new();
    std::io::stdin().read_line(&mut input)?;
    if !input.trim().eq_ignore_ascii_case("y") {
        println!("Cancelled.");
        return Ok(());
    }

    // A browser could start while the exact filesystem plan is awaiting
    // confirmation. Recheck the process precondition without rebuilding it.
    ensure_browsers_stopped(&cleaner, &selected)?;
    let result = prepared.execute()?;
    println!(
        "✅ Permanently removed {} browser data path(s) ({})",
        result.files_deleted,
        format_bytes(result.logical_bytes_removed)
    );
    for error in &result.errors {
        println!("  ⚠️  {error}");
    }

    Ok(())
}

fn parse_browser(name: &str) -> Result<Browser> {
    match name.to_lowercase().as_str() {
        "safari" => Ok(Browser::Safari),
        "chrome" => Ok(Browser::Chrome),
        "firefox" => Ok(Browser::Firefox),
        "arc" => Ok(Browser::Arc),
        "edge" => Ok(Browser::Edge),
        "brave" => Ok(Browser::Brave),
        "opera" => Ok(Browser::Opera),
        _ => anyhow::bail!(
            "unknown browser {name}; supported browsers: safari, chrome, firefox, arc, edge, brave, opera"
        ),
    }
}

fn ensure_browsers_stopped(cleaner: &PrivacyCleaner, data: &[BrowserData]) -> Result<()> {
    if let Some(running) = data
        .iter()
        .find(|entry| cleaner.is_browser_running(entry.browser))
    {
        anyhow::bail!(
            "{} is running; quit it, review the scan again, and retry",
            running.browser.name()
        );
    }
    Ok(())
}

fn browser_cleanup_candidates(data: &[BrowserData]) -> Vec<(std::path::PathBuf, u64)> {
    let mut paths = data
        .iter()
        .flat_map(|entry| entry.data_paths.iter().cloned())
        .collect::<Vec<_>>();
    paths.sort_by_key(|path| {
        let journal = path
            .to_str()
            .is_some_and(|value| value.ends_with("-wal") || value.ends_with("-shm"));
        !journal
    });
    let mut seen = BTreeSet::new();
    paths
        .into_iter()
        .filter(|path| seen.insert(path.clone()))
        .map(|path| {
            let size = calculate_dir_size(&path);
            (path, size)
        })
        .collect()
}

/// Mail command handler
pub(super) async fn cmd_mail(scan: bool, min_size: u64, clean: bool) -> Result<()> {
    // Check permissions first
    let perms = PermissionStatus::check();
    if !perms.full_disk_access {
        println!("⚠️  Warning: Full Disk Access not granted.");
        println!("   Some mail data may be inaccessible.");
        println!("   Run 'emerald-core permissions --grant' to fix this.\n");
    }

    let cleaner = MailCleaner::new()?;
    let min_bytes = min_size.saturating_mul(1024).saturating_mul(1024);

    if scan {
        println!("📧 Scanning mail attachments (min size: {min_size}MB)...\n");
        let attachments = cleaner.scan_attachments(min_bytes)?;

        if attachments.is_empty() {
            println!("No large attachments found.");
        } else {
            let total_size: u64 = attachments.iter().map(|a| a.size).sum();
            println!(
                "Found {} large attachments ({}):\n",
                attachments.len(),
                format_bytes(total_size)
            );

            for attachment in attachments.iter().take(20) {
                println!("  • {}", attachment.path.display());
                println!("    Size: {}", format_bytes(attachment.size));
                println!();
            }

            if attachments.len() > 20 {
                println!("... and {} more", attachments.len() - 20);
            }
        }
        return Ok(());
    }

    if clean {
        println!("🧹 Cleaning mail attachments...\n");
        let attachments = cleaner.scan_attachments(min_bytes)?;

        if attachments.is_empty() {
            println!("No attachments to clean.");
            return Ok(());
        }

        let candidates = attachments
            .iter()
            .filter(|attachment| attachment.is_safe_to_delete())
            .map(|attachment| (attachment.path.clone(), attachment.size))
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            println!("No scanner-approved derivative attachments to clean.");
            return Ok(());
        }
        let mut prepared =
            PreparedCliCleanup::prepare(CleanupFeature::MailAttachments, candidates, false)?;
        let preview = prepared.preview()?;
        println!("Found {} attachments to clean.", preview.planned_files);
        println!(
            "⚠️  {} {} attachment(s) ({}). This cannot be undone. Continue? [y/N]",
            prepared.action_label(),
            preview.planned_files,
            format_bytes(preview.bytes_freed)
        );

        let mut input = String::new();
        std::io::stdin().read_line(&mut input)?;

        if input.trim().to_lowercase() == "y" {
            let result = prepared.execute()?;
            println!("✅ Freed {}", result.human_readable_freed());
            if !result.is_success() {
                for err in &result.errors {
                    println!("  ⚠️  {err}");
                }
            }
        } else {
            println!("Cancelled.");
        }
    }

    Ok(())
}

/// Trash command handler
pub(super) fn cmd_trash(list: bool, empty: bool) -> Result<()> {
    let cleaner = TrashCleaner::new();

    if list {
        println!("🗑️  Scanning trash bins...\n");
        let bins = match cleaner.scan_trash_bins() {
            Ok(bins) => bins,
            Err(e) => {
                eprintln!("❌ Failed to scan trash bins: {e}");
                eprintln!("\n⚠️  Full Disk Access required:");
                eprintln!("   1. Open System Settings → Privacy & Security → Full Disk Access");
                eprintln!("   2. Add Terminal (or your terminal app) to the list");
                eprintln!("   3. Restart Terminal and try again\n");
                return Err(e);
            }
        };

        if bins.is_empty() {
            println!("All trash bins are empty.");
        } else {
            let total_size: u64 = bins.iter().map(|b| b.size).sum();
            println!(
                "Found {} trash bin(s) ({}):\n",
                bins.len(),
                format_bytes(total_size)
            );

            for bin in bins {
                println!("  • {}", bin.path.display());
                println!(
                    "    Files: {}, Size: {}",
                    bin.file_count,
                    format_bytes(bin.size)
                );
                println!();
            }
        }
        return Ok(());
    }

    if empty {
        println!("🗑️  Emptying trash bins...\n");
        let bins = cleaner.scan_trash_bins()?;

        if bins.is_empty() {
            println!("All trash bins are already empty.");
            return Ok(());
        }

        let candidates = trash_cleanup_candidates(&bins)?;
        if candidates.is_empty() {
            println!("All trash bins are already empty.");
            return Ok(());
        }
        let mut prepared =
            PreparedCliCleanup::prepare(CleanupFeature::EmptyTrash, candidates, false)?;
        let preview = prepared.preview()?;
        println!(
            "{} {} top-level Trash item(s) ({}).",
            prepared.action_label(),
            preview.planned_files,
            format_bytes(preview.bytes_freed)
        );
        println!("⚠️  This cannot be undone! Continue? [y/N]");

        let mut input = String::new();
        std::io::stdin().read_line(&mut input)?;

        if input.trim().to_lowercase() == "y" {
            let result = prepared.execute()?;
            println!(
                "✅ Permanently removed {} item(s) ({})",
                result.files_deleted,
                format_bytes(result.logical_bytes_removed)
            );
            for error in &result.errors {
                println!("  ⚠️  {error}");
            }
        } else {
            println!("Cancelled.");
        }
    }

    Ok(())
}

fn trash_cleanup_candidates(bins: &[TrashBin]) -> Result<Vec<(std::path::PathBuf, u64)>> {
    let mut candidates = Vec::new();
    for bin in bins {
        for entry in std::fs::read_dir(&bin.path)? {
            let path = entry?.path();
            let size = calculate_dir_size(&path);
            candidates.push((path, size));
        }
    }
    candidates.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(candidates)
}

/// Photo Junk command handler
pub(super) async fn cmd_photo_junk(clean: bool, dry_run: bool, json: bool) -> Result<()> {
    let scanner = PhotoJunkScanner::new();

    println!("📸 Scanning Photos library for junk...\n");
    let result = scanner.scan()?;

    if json {
        println!("{}", serde_json::to_string_pretty(&result)?);
        return Ok(());
    }

    match &result.library_path {
        Some(path) => println!("📁 Library: {}\n", path.display()),
        None => {
            println!("ℹ️  No Photos library found on this system.");
            return Ok(());
        }
    }

    if result.items.is_empty() {
        println!("✨ No photo junk found!");
        return Ok(());
    }

    println!(
        "Found {} items ({}):\n",
        result.items.len(),
        format_bytes(result.total_size)
    );

    for (name, size, count) in &result.category_breakdown {
        println!("  📂 {} — {} ({} files)", name, format_bytes(*size), count);
    }

    if clean || dry_run {
        println!();
        let candidates = result
            .items
            .iter()
            .filter(|item| item.category.is_safe_auto_clean())
            .map(|item| (item.path.clone(), item.size))
            .collect();
        let mut prepared =
            PreparedCliCleanup::prepare(CleanupFeature::PhotoJunk, candidates, dry_run)?;
        println!("Action: {}", prepared.action_label());
        let outcome = prepared.execute()?;
        if dry_run {
            println!(
                "🔍 Dry run: would permanently remove {}",
                format_bytes(outcome.bytes_freed)
            );
        } else {
            println!(
                "🗑️  Permanently removed {}",
                format_bytes(outcome.logical_bytes_removed)
            );
        }
    } else {
        println!("\n💡 Run with --clean to remove, or --dry-run to preview.");
    }

    Ok(())
}

/// Music Junk command handler
pub(super) async fn cmd_music_junk(
    clean: bool,
    include_backups: bool,
    dry_run: bool,
    json: bool,
) -> Result<()> {
    let scanner = MusicJunkScanner::new();

    println!("🎵 Scanning for iTunes/Music junk...\n");
    let result = scanner.scan()?;

    if json {
        println!("{}", serde_json::to_string_pretty(&result)?);
        return Ok(());
    }

    if result.items.is_empty() {
        println!("✨ No music junk found!");
        return Ok(());
    }

    println!(
        "Found {} items ({}):\n",
        result.items.len(),
        format_bytes(result.total_size)
    );

    for (name, size, count) in &result.category_breakdown {
        println!("  📂 {} — {} ({} items)", name, format_bytes(*size), count);
    }

    if result.ios_backup_count > 0 {
        println!(
            "\n  ⚠️  {} iOS backup(s) found ({}) — use --include-backups to clean",
            result.ios_backup_count,
            format_bytes(result.ios_backup_size)
        );
    }

    if clean || dry_run {
        println!();
        if include_backups {
            println!(
                "⚠️  iOS backups require exact selection in `ios-backups`; this command keeps them."
            );
        }
        let candidates = result
            .items
            .iter()
            .filter(|item| item.category.is_safe_auto_clean())
            .map(|item| (item.path.clone(), item.size))
            .collect();
        let mut prepared =
            PreparedCliCleanup::prepare(CleanupFeature::MusicJunk, candidates, dry_run)?;
        println!("Action: {}", prepared.action_label());
        let outcome = prepared.execute()?;
        if dry_run {
            println!(
                "🔍 Dry run: would permanently remove {}",
                format_bytes(outcome.bytes_freed)
            );
        } else {
            println!(
                "🗑️  Permanently removed {}",
                format_bytes(outcome.logical_bytes_removed)
            );
        }
    } else {
        println!("\n💡 Run with --clean to remove, or --dry-run to preview.");
    }

    Ok(())
}

/// Dev Junk command handler
pub(super) async fn cmd_dev_junk(clean: bool, dry_run: bool, json: bool) -> Result<()> {
    let scanner = DevJunkScanner::new();

    println!("🛠️  Scanning for developer tool caches...\n");
    let result = scanner.scan()?;

    if json {
        println!("{}", serde_json::to_string_pretty(&result)?);
        return Ok(());
    }

    if result.items.is_empty() {
        println!("✨ No developer caches found!");
        return Ok(());
    }

    println!(
        "Found {} cache location(s) ({}):\n",
        result.items.len(),
        format_bytes(result.total_size)
    );

    for (name, size, count) in &result.category_breakdown {
        println!(
            "  📂 {} — {} ({} location(s))",
            name,
            format_bytes(*size),
            count
        );
    }

    if clean || dry_run {
        println!();
        let candidates = result
            .items
            .iter()
            .map(|item| (item.path.clone(), item.size))
            .collect();
        let mut prepared =
            PreparedCliCleanup::prepare(CleanupFeature::DevJunk, candidates, dry_run)?;
        println!("Action: {}", prepared.action_label());
        let outcome = prepared.execute()?;
        if dry_run {
            println!(
                "🔍 Dry run: would permanently remove {}",
                format_bytes(outcome.bytes_freed)
            );
        } else {
            println!(
                "🗑️  Permanently removed {}",
                format_bytes(outcome.logical_bytes_removed)
            );
        }
    } else {
        println!("\n💡 Run with --clean to remove, or --dry-run to preview.");
    }

    Ok(())
}

/// Broken Preferences command handler
pub(super) async fn cmd_broken_prefs(json: bool) -> Result<()> {
    println!("🔍 Scanning ~/Library/Preferences for corrupt plists...\n");
    let result = BrokenPreferencesScanner::new().scan()?;

    if json {
        println!("{}", serde_json::to_string_pretty(&result)?);
        return Ok(());
    }

    if result.items.is_empty() {
        println!(
            "✨ No broken preferences found ({} plists checked).",
            result.total_scanned
        );
        return Ok(());
    }

    println!(
        "Found {} corrupt preference(s) of {} checked:\n",
        result.items.len(),
        result.total_scanned
    );
    for item in &result.items {
        println!("  ⚠️  {}", item.path.display());
        println!("      {} · {}", format_bytes(item.size), item.error);
    }
    println!("\n💡 Quit the owning app, then remove the file — it rebuilds clean defaults.");

    Ok(())
}

fn protected_ios_backup_paths(items: &[FfiIosBackup]) -> std::collections::HashSet<&str> {
    let mut newest_by_device = std::collections::HashMap::<&str, &FfiIosBackup>::new();
    let mut protected = std::collections::HashSet::<&str>::new();
    for item in items {
        let Some(device_id) = item.device_id.as_deref().filter(|id| !id.trim().is_empty()) else {
            protected.insert(item.path.as_str());
            continue;
        };
        let replace = newest_by_device.get(device_id).is_none_or(|current| {
            (item.last_backup_unix.unwrap_or(0), item.path.as_str())
                > (current.last_backup_unix.unwrap_or(0), current.path.as_str())
        });
        if replace {
            newest_by_device.insert(device_id, item);
        }
    }
    protected.extend(newest_by_device.values().map(|item| item.path.as_str()));
    protected
}

fn resolve_reviewed_ios_backup_paths(
    items: &[FfiIosBackup],
    selectors: &[String],
) -> Result<Vec<String>> {
    let paths = items
        .iter()
        .map(|item| item.path.clone())
        .collect::<Vec<_>>();
    let selected = super::resolve_explicit_paths(&paths, selectors)?;
    let protected = protected_ios_backup_paths(items);
    if let Some(path) = selected
        .iter()
        .find(|path| protected.contains(path.as_str()))
    {
        anyhow::bail!(
            "cannot select newest backup {path}; each device's newest restore point is protected"
        );
    }
    Ok(selected)
}

/// iOS device backups command handler.
///
/// Cleanup uses the reviewed Permanent default and submits only the explicit
/// path/index subset; each device's newest restore point remains protected.
pub(super) async fn cmd_ios_backups(
    clean: bool,
    selected: Vec<String>,
    dry_run: bool,
    json: bool,
) -> Result<()> {
    let engine = EmeraldEngine::new();

    println!("📱 Scanning for iOS device backups...\n");
    let result = engine.scan_ios_backups()?;

    if json {
        let value = serde_json::json!({
            "items": result.items.iter().map(|item| serde_json::json!({
                "path": item.path,
                "device_name": item.device_name,
                "device_id": item.device_id,
                "product_type": item.product_type,
                "ios_version": item.ios_version,
                "last_backup_unix": item.last_backup_unix,
                "size": item.size,
                "is_encrypted": item.is_encrypted,
            })).collect::<Vec<_>>(),
            "total_size": result.total_size,
        });
        println!("{}", serde_json::to_string_pretty(&value)?);
        return Ok(());
    }

    if result.items.is_empty() {
        println!("✨ No iOS device backups found.");
        println!("   (If you have backups, Full Disk Access may be required to read them.)");
        return Ok(());
    }

    println!(
        "Found {} backup(s) ({}):\n",
        result.items.len(),
        format_bytes(result.total_size)
    );

    for (index, backup) in result.items.iter().enumerate() {
        let name = backup.device_name.as_deref().unwrap_or("Unknown device");
        let version = backup
            .ios_version
            .as_deref()
            .map(|v| format!("iOS {v}"))
            .unwrap_or_else(|| "unknown iOS".to_string());
        let lock = if backup.is_encrypted { "🔒" } else { "  " };
        let age = backup
            .last_backup_unix
            .map(format_age)
            .unwrap_or_else(|| "date unknown".to_string());
        println!(
            "  {}. {} 📱 {} — {} · {} · {}\n     {}",
            index + 1,
            lock,
            name,
            format_bytes(backup.size),
            version,
            age,
            backup.path
        );
    }

    if clean || dry_run {
        println!();
        let selected_paths = resolve_reviewed_ios_backup_paths(&result.items, &selected)?;
        let outcome = engine.cleanup(
            selected_paths,
            FfiCleanupOptions {
                use_trash: false,
                secure_delete: false,
                force: false,
                dry_run,
            },
            FfiFeature::IosBackupsClean,
        )?;
        if dry_run {
            println!(
                "🔍 Dry run: would permanently remove {} item(s) ({})",
                outcome.planned_files,
                format_bytes(outcome.bytes_freed)
            );
        } else {
            println!(
                "🗑️  Permanently removed {} item(s) ({})",
                outcome.files_deleted,
                format_bytes(outcome.logical_bytes_removed)
            );
        }
    } else {
        println!(
            "\n💡 Review the numbered list, then use --clean --select <PATH_OR_INDEX> (repeat --select for more), or --dry-run with the same selection."
        );
    }

    Ok(())
}

/// Format a Unix timestamp as a coarse "N days/months ago" age.
fn format_age(unix_secs: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if now <= unix_secs {
        return "just now".to_string();
    }
    let days = (now - unix_secs) / 86_400;
    match days {
        0 => "today".to_string(),
        1 => "1 day ago".to_string(),
        2..=59 => format!("{days} days ago"),
        _ => format!("{} months ago", days / 30),
    }
}

pub(super) async fn cmd_privacy_traces(clean: bool, dry_run: bool, json: bool) -> Result<()> {
    let scanner = PrivacyTracesScanner::new();

    println!("🕵️  Scanning for privacy traces...\n");
    let result = scanner.scan()?;

    if json {
        println!("{}", serde_json::to_string_pretty(&result)?);
        return Ok(());
    }

    if result.categories.is_empty() {
        println!("✨ No privacy traces found.");
        return Ok(());
    }

    println!(
        "Found {} ({}) across {} categor(ies):\n",
        result
            .categories
            .iter()
            .map(|c| c.items.len())
            .sum::<usize>(),
        format_bytes(result.total_size),
        result.categories.len()
    );

    for category in &result.categories {
        println!(
            "  {} — {}",
            category_label(category.category.id()),
            format_bytes(category.total_size)
        );
        for item in &category.items {
            println!("      • {} ({})", item.label, format_bytes(item.size));
        }
    }

    if clean || dry_run {
        println!();
        let items: Vec<PrivacyTraceItem> = result
            .categories
            .iter()
            .flat_map(|c| c.items.clone())
            .collect();
        let candidates = items
            .iter()
            .map(|item| (item.path.clone(), item.size))
            .collect();
        let mut prepared =
            PreparedCliCleanup::prepare(CleanupFeature::PrivacyTraces, candidates, dry_run)?;
        println!("Action: {}", prepared.action_label());
        let outcome = prepared.execute()?;
        if dry_run {
            println!(
                "🔍 Dry run: would permanently remove {}",
                format_bytes(outcome.bytes_freed)
            );
        } else {
            println!(
                "🗑️  Permanently removed {}",
                format_bytes(outcome.logical_bytes_removed)
            );
        }
    } else {
        println!("\n💡 Run with --clean to permanently remove, or --dry-run to preview.");
    }

    Ok(())
}

/// Friendly category header for the CLI, keyed by the stable category id.
fn category_label(id: &str) -> &'static str {
    match id {
        "recent_items" => "Recent Items",
        "messages_cache" => "Messages Cache",
        "app_caches" => "App Caches (Slack/Discord)",
        _ => "Privacy Traces",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emerald_core::models::{FileInfo, JunkCategory};

    #[test]
    fn permanent_preview_confirmation_action_is_bound_to_executed_plan() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("confirmed.txt");
        std::fs::write(&path, b"confirmed").unwrap();
        let files = vec![FileInfo {
            path: path.clone(),
            size: 9,
            category: JunkCategory::SystemJunk,
            modified: None,
            is_safe_to_delete: true,
        }];
        let cleaner = Cleaner::new();
        let plan = cleaner
            .prepare_cleanup(
                &files,
                &CleanupOptions::permanent(),
                MutationScope::confined_to(temp.path()).unwrap(),
            )
            .unwrap();

        assert_eq!(confirmation_action(&plan), "Delete permanently");
        let result = cleaner.execute_cleanup(plan).unwrap();

        assert_eq!(result.mode, DeletionMode::PermanentDelete);
        assert!(!path.exists());
    }

    #[test]
    fn browser_privacy_cli_prepares_and_consumes_one_exact_plan() {
        let source = include_str!("clean.rs");
        let handler = source
            .split("pub(super) async fn cmd_privacy")
            .nth(1)
            .unwrap()
            .split("/// Mail command handler")
            .next()
            .unwrap();

        assert!(handler.contains("scan_browsers"));
        assert!(handler.contains("PreparedCliCleanup::prepare"));
        assert!(handler.contains("prepared.action_label()"));
        assert!(handler.contains("prepared.execute()"));
        assert!(!handler.contains("clean_browser("));
    }

    #[test]
    fn empty_trash_cli_prepares_and_consumes_one_exact_plan() {
        let source = include_str!("clean.rs");
        let handler = source
            .split("pub(super) fn cmd_trash")
            .nth(1)
            .unwrap()
            .split("/// Photo Junk command handler")
            .next()
            .unwrap();

        assert!(handler.contains("scan_trash_bins"));
        assert!(handler.contains("PreparedCliCleanup::prepare"));
        assert!(handler.contains("prepared.action_label()"));
        assert!(handler.contains("prepared.execute()"));
        assert!(!handler.contains("cleaner.empty_trash"));
    }

    #[test]
    fn ios_backup_cli_has_no_raw_scanner_mutation_authority() {
        let source = include_str!("clean.rs");
        let handler = source
            .split("pub(super) async fn cmd_ios_backups")
            .nth(1)
            .unwrap()
            .split("fn format_age")
            .next()
            .unwrap();
        assert!(handler.contains("EmeraldEngine::new"));
        assert!(handler.contains("scan_ios_backups"));
        assert!(handler.contains("FfiFeature::IosBackupsClean"));
        assert!(handler.contains("resolve_reviewed_ios_backup_paths"));
        assert!(handler.contains("use_trash: false"));
        assert!(!handler.contains("IosBackupScanner"));
        assert!(!handler.contains("scanner.clean"));
    }

    #[test]
    fn ios_backup_cli_bulk_selection_keeps_each_devices_newest_backup() {
        let backup =
            |path: &str, device: Option<&str>, device_id: Option<&str>, timestamp| FfiIosBackup {
                path: path.into(),
                device_name: device.map(str::to_owned),
                device_id: device_id.map(str::to_owned),
                product_type: None,
                ios_version: None,
                last_backup_unix: Some(timestamp),
                size: 1,
                is_encrypted: false,
            };
        let items = vec![
            backup("a-old", Some("iPhone"), Some("stable-a"), 1),
            backup("a-new", Some("iPhone"), Some("stable-a"), 2),
            backup("b-only", Some("iPhone"), Some("stable-b"), 3),
            backup("unnamed-a", None, Some("stable-c"), 4),
            backup("unnamed-b", None, Some("stable-d"), 5),
            backup("ambiguous", None, None, 0),
        ];

        assert_eq!(
            resolve_reviewed_ios_backup_paths(&items, &["1".into()]).unwrap(),
            vec!["a-old"]
        );
        assert!(resolve_reviewed_ios_backup_paths(&items, &["2".into()]).is_err());
    }

    #[test]
    fn reviewed_selection_ios_backups_requires_explicit_subset_and_protects_newest() {
        let backup = |path: &str, timestamp| FfiIosBackup {
            path: path.into(),
            device_name: Some("iPhone".into()),
            device_id: Some("stable-a".into()),
            product_type: None,
            ios_version: None,
            last_backup_unix: Some(timestamp),
            size: 1,
            is_encrypted: false,
        };
        let items = vec![backup("a-old", 1), backup("a-new", 2)];

        let error = resolve_reviewed_ios_backup_paths(&items, &[]).unwrap_err();
        assert!(error.to_string().contains("--select"));
        assert_eq!(
            resolve_reviewed_ios_backup_paths(&items, &["1".into()]).unwrap(),
            vec!["a-old"]
        );
        let error = resolve_reviewed_ios_backup_paths(&items, &["2".into()]).unwrap_err();
        assert!(error.to_string().contains("newest"));
    }
}
