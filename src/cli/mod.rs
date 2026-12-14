//! Emerald Core CLI — argument parsing, subcommand tree, and dispatcher.
//!
//! Mounted at [`crate::cli`] (the `main` binary's module tree, not the
//! library). `src/main.rs` parses into [`Cli`] and calls [`run`], which
//! dispatches each subcommand into a per-domain handler module:
//!
//! - `admin`      — `permissions`, `config`
//! - `clean`      — `clean`, `privacy`, `mail`, `trash`, `photo-junk`, `music-junk`
//! - `files`      — `uninstall`, `extensions`, `updates`, `cloud`
//! - `monitor`    — `status`, `top`, `battery`, `devices`, `network`, `realtime`
//! - `protection` — `protection`
//! - `scan`       — `scan`, `smart-scan`, `large-files`, `old-files`, `downloads`, `similar-images`
//! - `system`     — `speed`, `startup`, `tips`, `schedule`
//!
//! # Usage
//!
//! ```bash
//! # Quick scan for junk files
//! emerald-core scan
//!
//! # Full system scan
//! emerald-core scan --full
//!
//! # Clean junk files
//! emerald-core clean
//!
//! # Show system status
//! emerald-core status
//! ```

use anyhow::{bail, Result};
use clap::{Parser, Subcommand};
use tracing::{info, Level};
use tracing_subscriber::FmtSubscriber;

use emerald_core::{APP_NAME, VERSION};

mod admin;
mod clean;
mod files;
mod monitor;
mod mutation;
mod protection;
mod scan;
mod system;

fn resolve_explicit_paths(paths: &[String], selectors: &[String]) -> Result<Vec<String>> {
    if selectors.is_empty() {
        bail!("no items selected; pass --select <PATH_OR_INDEX> after reviewing the numbered scan");
    }

    let mut selected = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for selector in selectors {
        let path = match selector.parse::<usize>() {
            Ok(index) if index > 0 && index <= paths.len() => paths[index - 1].as_str(),
            Ok(index) => bail!(
                "selection index {index} is out of range; choose 1 through {}",
                paths.len()
            ),
            Err(_) => paths
                .iter()
                .find(|path| path.as_str() == selector)
                .map(String::as_str)
                .ok_or_else(|| {
                    anyhow::anyhow!("selected path was not present in this scan: {selector}")
                })?,
        };
        if seen.insert(path.to_owned()) {
            selected.push(path.to_owned());
        }
    }
    Ok(selected)
}

/// Emerald Core - macOS System Optimization Tool
#[derive(Parser)]
#[command(name = "emerald-core")]
#[command(author = "Emerald Core Team")]
#[command(version = VERSION)]
#[command(about = "A blazing-fast, memory-safe system optimization engine for macOS")]
struct Cli {
    /// Verbose output
    #[arg(short, long, global = true)]
    verbose: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Scan for junk files
    Scan {
        /// Full scan (includes large files and disk analysis)
        #[arg(short, long)]
        full: bool,

        /// Find duplicate files
        #[arg(short, long)]
        duplicates: bool,

        /// Output results as JSON
        #[arg(long)]
        json: bool,
    },

    /// Clean junk files (dry-run by default; pass --yes to execute)
    Clean {
        /// Request permanent deletion (subject to the feature's deletion policy)
        #[arg(long, conflicts_with = "trash")]
        no_trash: bool,

        /// Request Trash (fails when the feature policy does not allow it)
        #[arg(long, conflicts_with = "no_trash")]
        trash: bool,

        /// Actually execute deletion (without this flag, only a dry-run preview is shown)
        #[arg(short = 'y', long)]
        yes: bool,

        /// Force clean without interactive confirmation (implies --yes)
        #[arg(short, long)]
        force: bool,
    },

    /// Show system status
    Status {
        /// Watch mode (continuous updates)
        #[arg(short, long)]
        watch: bool,

        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Show top processes by resource usage
    Top {
        /// Number of processes to show
        #[arg(short, long, default_value = "10")]
        count: usize,

        /// Sort by memory instead of CPU
        #[arg(short, long, conflicts_with = "network")]
        memory: bool,

        /// Sort by network usage (bytes_in + bytes_out). Spawns `nettop`
        /// for a one-shot snapshot — adds ~200–500 ms latency vs CPU/Memory
        /// modes which read from the in-process `sysinfo` snapshot.
        #[arg(short, long, conflicts_with = "memory")]
        network: bool,
    },

    /// Check permissions
    Permissions {
        /// Open System Preferences to grant permissions
        #[arg(short, long)]
        grant: bool,
    },

    /// Manage configuration
    Config {
        /// Show current configuration
        #[arg(short, long)]
        show: bool,

        /// Reset to defaults
        #[arg(short, long)]
        reset: bool,
    },

    /// Show the cleanup activity history
    Activity {
        /// How many days back to show (default 30)
        #[arg(long, default_value_t = 30)]
        days: u64,

        /// Output as JSON
        #[arg(long)]
        json: bool,

        /// Erase the entire activity history
        #[arg(long)]
        clear: bool,

        /// Prune events older than N days, then exit
        #[arg(long)]
        prune: Option<u64>,
    },

    /// Inventory installed System Extensions; optionally deactivate one
    SystemExtensions {
        /// Deactivate the extension with this bundle ID (Endpoint Security is refused)
        #[arg(long)]
        deactivate: Option<String>,

        /// Actually perform the deactivation (requires admin); default is dry-run
        #[arg(long)]
        apply: bool,

        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Uninstall applications completely (dry-run by default; pass --yes to execute)
    Uninstall {
        /// List all installed apps
        #[arg(short, long)]
        list: bool,

        /// Filter the --list output: all | unused | unsigned | appstore
        #[arg(long)]
        filter: Option<String>,

        /// App name to uninstall
        app_name: Option<String>,

        /// Keep leftovers (skip leftover removal; default: remove leftovers)
        #[arg(long)]
        keep_leftovers: bool,

        /// Actually execute uninstall (without this flag, only a preview is shown)
        #[arg(short = 'y', long)]
        yes: bool,
    },

    /// Clean browser data (history, cookies, cache)
    Privacy {
        /// List available browsers
        #[arg(short, long)]
        list: bool,

        /// Browser to clean (safari, chrome, firefox, arc, edge)
        #[arg(short, long)]
        browser: Option<String>,

        /// Clean all browsers
        #[arg(short, long)]
        all: bool,
    },

    /// Manage mail attachments
    Mail {
        /// Scan for large attachments
        #[arg(short, long)]
        scan: bool,

        /// Minimum size in MB
        #[arg(long, default_value = "10")]
        min_size: u64,

        /// Clean attachments
        #[arg(short, long)]
        clean: bool,
    },

    /// Manage trash bins
    Trash {
        /// List all trash bins
        #[arg(short, long)]
        list: bool,

        /// Empty all trash bins
        #[arg(short, long)]
        empty: bool,
    },

    /// Manage startup items and login items
    Startup {
        /// List all startup items
        #[arg(short, long)]
        list: bool,

        /// Disable a startup item by name
        #[arg(short, long)]
        disable: Option<String>,

        /// Delete a startup item by name
        #[arg(short = 'x', long)]
        delete: Option<String>,

        /// List broken login items (targets that no longer exist)
        #[arg(short, long)]
        broken: bool,
    },

    /// Find large and old files
    LargeFiles {
        /// Minimum size in MB
        #[arg(long, default_value = "100")]
        min_size: u64,

        /// Minimum age in days
        #[arg(long, default_value = "365")]
        min_age: u64,

        /// Maximum results
        #[arg(long, default_value = "100")]
        max_results: usize,
    },

    /// Find old unused files (not accessed for a long time)
    OldFiles {
        /// Minimum age in days (default: 365 = 1 year)
        #[arg(long, default_value = "365")]
        min_age: u64,

        /// Minimum size in bytes to include (default: 1MB, filters tiny files)
        #[arg(long, default_value = "1")]
        min_size_mb: u64,

        /// Sort by: size, age (default: age)
        #[arg(long, default_value = "age")]
        sort: String,

        /// Maximum results
        #[arg(long, default_value = "100")]
        max_results: usize,

        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Scan ~/Downloads for cleanup: installers, archives, duplicates, incomplete, old files
    Downloads {
        /// Minimum age in days for "old" classification (default: 90)
        #[arg(long, default_value = "90")]
        old_days: u64,

        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Smart Care - 5-axis one-click optimization (Cleanup/Protection/Performance/Applications/My Clutter)
    SmartScan {
        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Protection - scan for malware and threats
    Protection {
        /// Quick scan — high-risk paths only (fastest)
        #[arg(long)]
        quick: bool,

        /// Normal scan — adds /Applications (default)
        #[arg(long)]
        normal: bool,

        /// Deep scan — all paths with thorough traversal (slowest)
        #[arg(short, long)]
        deep: bool,

        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Manage the signed malware rule feed (YARA bundle updates)
    MalwareFeed {
        /// Install a signed rule bundle from this manifest file
        #[arg(long, value_name = "PATH")]
        install: Option<String>,

        /// Detached signature file for --install (base64 Ed25519)
        #[arg(long, value_name = "PATH")]
        sig: Option<String>,

        /// Fetch and install the signed bundle over the network (HTTPS)
        #[arg(long)]
        update: bool,

        /// Manifest URL for --update (overrides the built-in default)
        #[arg(long, value_name = "URL")]
        update_url: Option<String>,

        /// Detached-signature URL for --update (overrides the built-in default)
        #[arg(long, value_name = "URL")]
        sig_url: Option<String>,

        /// Remove any installed feed, reverting to built-in rules
        #[arg(long)]
        clear: bool,

        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Speed optimization and maintenance
    Speed {
        #[command(subcommand)]
        command: SpeedCommand,
    },

    /// Scan Photos library for junk (thumbnails, renders, face caches)
    PhotoJunk {
        /// Clean found junk (default: scan only)
        #[arg(long)]
        clean: bool,

        /// Dry run (show what would be deleted)
        #[arg(long)]
        dry_run: bool,

        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Scan for iTunes/Music junk (iOS backups, artwork cache, podcasts)
    MusicJunk {
        /// Clean found junk (default: scan only)
        #[arg(long)]
        clean: bool,

        /// Also delete iOS device backups (large, use with caution)
        #[arg(long)]
        include_backups: bool,

        /// Dry run (show what would be deleted)
        #[arg(long)]
        dry_run: bool,

        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Scan for developer tool caches (Xcode, npm, cargo, Go, …)
    DevJunk {
        /// Clean found caches (default: scan only)
        #[arg(long)]
        clean: bool,

        /// Dry run (show what would be deleted)
        #[arg(long)]
        dry_run: bool,

        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Find corrupt preference plists (`plutil -lint`)
    BrokenPrefs {
        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Find local iOS/iPadOS device backups (MobileSync)
    IosBackups {
        /// Permanently remove explicitly selected backups (default: scan only)
        #[arg(long)]
        clean: bool,

        /// Exact backup path or 1-based scan index; repeat to select multiple backups
        #[arg(long = "select", value_name = "PATH_OR_INDEX")]
        selected: Vec<String>,

        /// Dry run (show what would be removed)
        #[arg(long)]
        dry_run: bool,

        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Find non-browser privacy traces (recent items, Messages cache, app caches)
    PrivacyTraces {
        /// Permanently remove found traces (default: scan only)
        #[arg(long)]
        clean: bool,

        /// Dry run (show what would be removed)
        #[arg(long)]
        dry_run: bool,

        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Find macOS screenshots on the Desktop / capture location
    Screenshots {
        /// Move explicitly selected screenshots to Trash (default: scan only)
        #[arg(long)]
        clean: bool,

        /// Exact screenshot path or 1-based scan index; repeat to select multiple screenshots
        #[arg(long = "select", value_name = "PATH_OR_INDEX")]
        selected: Vec<String>,

        /// Dry run (show what would be removed)
        #[arg(long)]
        dry_run: bool,

        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Find installer files in ~/Downloads whose app is already installed
    Installers {
        /// Permanently remove already-installed installers (default: scan only)
        #[arg(long)]
        clean: bool,

        /// Compatibility flag; unmatched installers remain protected
        #[arg(long)]
        all: bool,

        /// Dry run (show what would be removed)
        #[arg(long)]
        dry_run: bool,

        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Find universal app binaries and reclaim space by removing the unused CPU-arch slice
    UniversalBinaries {
        /// Transactionally strip the non-host architecture after verifying the replacement
        #[arg(long)]
        apply: bool,

        /// Preview the thinning without changing anything
        #[arg(long)]
        dry_run: bool,

        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Reset an app to first-launch state (keeps the .app, permanently deletes selected support state)
    ResetApp {
        /// App name or bundle ID to reset (omit and pass --list to enumerate)
        app: Option<String>,

        /// List installed apps that can be reset
        #[arg(short, long)]
        list: bool,

        /// Tiers to reset, comma-separated
        /// (caches,saved_state,logs,preferences,user_data). Default: safe tiers only.
        #[arg(long)]
        categories: Option<String>,

        /// Permanently delete the selected tiers (default: preview only)
        #[arg(long)]
        apply: bool,

        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Show battery health information (MacBook only)
    Battery {
        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// List connected devices (USB drives, external disks, peripherals)
    Devices {
        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Get context-aware optimization tips based on current system state
    Tips {
        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Manage macOS extensions (Safari, Spotlight, QuickLook, Internet Plugins, Preference Panes, Chrome, Firefox)
    Extensions {
        /// List all extensions
        #[arg(short, long)]
        list: bool,

        /// Filter by category (safari, spotlight, quicklook, internet, prefpane, chrome, firefox)
        #[arg(short, long)]
        category: Option<String>,

        /// Remove an extension by name (user-installed only)
        #[arg(short, long)]
        remove: Option<String>,

        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Network monitoring and speed test
    Network {
        /// Show network status (interfaces, Wi-Fi, traffic)
        #[arg(short, long)]
        status: bool,

        /// Run download speed test
        #[arg(long)]
        speed_test: bool,

        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Find visually similar images using perceptual hashing
    SimilarImages {
        /// Directory to scan (default: ~/Pictures)
        #[arg(short, long)]
        path: Option<String>,

        /// Similarity threshold 0-64 (lower = stricter, default: 8)
        #[arg(short, long, default_value = "8")]
        threshold: u32,

        /// Minimum file size in KB (default: 10)
        #[arg(long, default_value = "10")]
        min_size_kb: u64,

        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Check installed apps for available updates (Homebrew Cask, Mac App Store, Sparkle)
    Updates {
        /// Check Homebrew Cask updates only
        #[arg(long)]
        brew: bool,

        /// Check Mac App Store updates only
        #[arg(long)]
        mas: bool,

        /// Check Sparkle-capable apps only
        #[arg(long)]
        sparkle: bool,

        /// Actually execute the updates (without this flag, only shows what's available)
        #[arg(long)]
        update: bool,

        /// Update only a specific app by name (used with --update)
        #[arg(long)]
        name: Option<String>,

        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Scan cloud storage folders for reclaimable space (iCloud, Google Drive, OneDrive, Dropbox)
    Cloud {
        /// Show only a specific provider (icloud, gdrive, onedrive, dropbox)
        #[arg(short, long)]
        provider: Option<String>,

        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Manage automatic cleanup schedule (launchd)
    Schedule {
        /// Enable schedule (daily, weekly, monthly)
        #[arg(short, long)]
        enable: Option<String>,

        /// Disable current schedule
        #[arg(short, long)]
        disable: bool,

        /// Show schedule status
        #[arg(long)]
        status: bool,

        /// Schedule hour (0-23, default: 3)
        #[arg(long, default_value = "3")]
        hour: u8,

        /// Schedule minute (0-59, default: 0)
        #[arg(long, default_value = "0")]
        minute: u8,

        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Real-time file system protection — watch high-risk directories for threats
    Realtime {
        /// Watch duration in seconds (0 = until Ctrl+C, default: 0)
        #[arg(short, long, default_value = "0")]
        duration: u64,

        /// Output as JSON
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum SpeedCommand {
    /// Run all optimizations
    Optimize {
        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Free up RAM (purge memory)
    Ram,

    /// Flush DNS cache
    Dns,

    /// Run maintenance scripts
    Maintenance {
        /// Period: daily, weekly, monthly
        #[arg(default_value = "daily")]
        period: String,
    },

    /// Reindex Spotlight search
    Spotlight,

    /// Speed up Mail.app (rebuild envelope index)
    Mail,

    /// Repair disk permissions
    Disk,

    /// Thin Time Machine local snapshots
    Timemachine,

    /// Rebuild Launch Services database (fix \"Open With\" duplicates)
    Launchservices,
}

/// Run the CLI — parse args, initialize logging, dispatch to the matching
/// command handler. Called from `src/main.rs` inside the `#[tokio::main]`
/// runtime so the binary entrypoint stays a one-liner.
pub async fn run() -> Result<()> {
    let cli = Cli::parse();

    // Initialize logging
    let log_level = if cli.verbose {
        Level::DEBUG
    } else {
        Level::INFO
    };
    FmtSubscriber::builder()
        .with_max_level(log_level)
        .with_target(false)
        .init();

    info!("{} v{}", APP_NAME, VERSION);

    match cli.command {
        Commands::Scan {
            full,
            duplicates,
            json,
        } => {
            scan::cmd_scan(full, duplicates, json).await?;
        }
        Commands::Clean {
            no_trash,
            trash,
            yes,
            force,
        } => {
            // dry_run unless --yes or --force is passed
            let dry_run = !yes && !force;
            let selected_mode = if trash {
                Some(emerald_core::cleaner::DeletionMode::Trash)
            } else if no_trash {
                Some(emerald_core::cleaner::DeletionMode::PermanentDelete)
            } else {
                None
            };
            clean::cmd_clean(selected_mode, force, dry_run).await?;
        }
        Commands::Status { watch, json } => {
            monitor::cmd_status(watch, json).await?;
        }
        Commands::Top {
            count,
            memory,
            network,
        } => {
            monitor::cmd_top(count, memory, network).await?;
        }
        Commands::Permissions { grant } => admin::cmd_permissions(grant)?,
        Commands::Config { show, reset } => {
            admin::cmd_config(show, reset)?;
        }
        Commands::Activity {
            days,
            json,
            clear,
            prune,
        } => {
            admin::cmd_activity(days, json, clear, prune)?;
        }
        Commands::SystemExtensions {
            deactivate,
            apply,
            json,
        } => {
            admin::cmd_system_extensions(deactivate, apply, json)?;
        }
        Commands::Uninstall {
            list,
            filter,
            app_name,
            keep_leftovers,
            yes,
        } => {
            // Dry-run unless --yes. Previously the preview message was printed
            // but cmd_uninstall executed regardless — a real uninstall on a
            // supposed preview. cmd_uninstall now honors dry_run.
            files::cmd_uninstall(list, filter, app_name, !keep_leftovers, !yes)?;
        }
        Commands::Privacy { list, browser, all } => {
            clean::cmd_privacy(list, browser, all).await?;
        }
        Commands::Mail {
            scan,
            min_size,
            clean,
        } => {
            clean::cmd_mail(scan, min_size, clean).await?;
        }
        Commands::Trash { list, empty } => {
            clean::cmd_trash(list, empty)?;
        }
        Commands::Startup {
            list,
            disable,
            delete,
            broken,
        } => {
            system::cmd_startup(list, disable, delete, broken)?;
        }
        Commands::LargeFiles {
            min_size,
            min_age,
            max_results,
        } => {
            scan::cmd_large_files(min_size, min_age, max_results).await?;
        }
        Commands::OldFiles {
            min_age,
            min_size_mb,
            sort,
            max_results,
            json,
        } => {
            scan::cmd_old_files(min_age, min_size_mb, sort, max_results, json).await?;
        }
        Commands::Downloads { old_days, json } => {
            scan::cmd_downloads(old_days, json)?;
        }
        Commands::SmartScan { json } => {
            scan::cmd_smart_scan(json).await?;
        }
        Commands::Protection {
            quick,
            normal: _,
            deep,
            json,
        } => {
            let depth = if deep {
                emerald_core::models::protection::ScanDepth::Deep
            } else if quick {
                emerald_core::models::protection::ScanDepth::Quick
            } else {
                // Default is Normal (or explicit --normal)
                emerald_core::models::protection::ScanDepth::Normal
            };
            protection::cmd_protection(depth, json).await?;
        }
        Commands::MalwareFeed {
            install,
            sig,
            update,
            update_url,
            sig_url,
            clear,
            json,
        } => {
            protection::cmd_malware_feed(install, sig, update, update_url, sig_url, clear, json)?;
        }
        Commands::Speed { command } => {
            system::cmd_speed(command)?;
        }
        Commands::PhotoJunk {
            clean,
            dry_run,
            json,
        } => {
            clean::cmd_photo_junk(clean, dry_run, json).await?;
        }
        Commands::MusicJunk {
            clean,
            include_backups,
            dry_run,
            json,
        } => {
            clean::cmd_music_junk(clean, include_backups, dry_run, json).await?;
        }
        Commands::DevJunk {
            clean,
            dry_run,
            json,
        } => {
            clean::cmd_dev_junk(clean, dry_run, json).await?;
        }
        Commands::BrokenPrefs { json } => {
            clean::cmd_broken_prefs(json).await?;
        }
        Commands::IosBackups {
            clean,
            selected,
            dry_run,
            json,
        } => {
            clean::cmd_ios_backups(clean, selected, dry_run, json).await?;
        }
        Commands::PrivacyTraces {
            clean,
            dry_run,
            json,
        } => {
            clean::cmd_privacy_traces(clean, dry_run, json).await?;
        }
        Commands::Screenshots {
            clean,
            selected,
            dry_run,
            json,
        } => {
            scan::cmd_screenshots(clean, selected, dry_run, json)?;
        }
        Commands::Installers {
            clean,
            all,
            dry_run,
            json,
        } => {
            scan::cmd_installers(clean, all, dry_run, json)?;
        }
        Commands::UniversalBinaries {
            apply,
            dry_run,
            json,
        } => {
            scan::cmd_universal_binaries(apply, dry_run, json)?;
        }
        Commands::ResetApp {
            app,
            list,
            categories,
            apply,
            json,
        } => {
            files::cmd_reset_app(app, list, categories, apply, json)?;
        }
        Commands::Battery { json } => {
            monitor::cmd_battery(json).await?;
        }
        Commands::Devices { json } => {
            monitor::cmd_devices(json)?;
        }
        Commands::Tips { json } => {
            system::cmd_tips(json)?;
        }
        Commands::Extensions {
            list,
            category,
            remove,
            json,
        } => {
            files::cmd_extensions(list, category, remove, json)?;
        }
        Commands::Network {
            status,
            speed_test,
            json,
        } => {
            monitor::cmd_network(status, speed_test, json)?;
        }
        Commands::SimilarImages {
            path,
            threshold,
            min_size_kb,
            json,
        } => {
            scan::cmd_similar_images(path, threshold, min_size_kb, json)?;
        }
        Commands::Updates {
            brew,
            mas,
            sparkle,
            update,
            name,
            json,
        } => {
            files::cmd_updates(brew, mas, sparkle, update, name, json)?;
        }
        Commands::Cloud { provider, json } => {
            files::cmd_cloud(provider, json)?;
        }
        Commands::Schedule {
            enable,
            disable,
            status,
            hour,
            minute,
            json,
        } => {
            system::cmd_schedule(enable, disable, status, hour, minute, json)?;
        }
        Commands::Realtime { duration, json } => {
            monitor::cmd_realtime(duration, json).await?;
        }
    }

    Ok(())
}
