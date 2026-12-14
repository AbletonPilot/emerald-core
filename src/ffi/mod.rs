//! FFI interface module
//!
//! Bridges Emerald Core's internal types to FFI-safe types
//! using UniFFI proc macros for automatic Swift/Kotlin binding generation.
//!
//! ## Module structure
//!
//! - [`error`] — `EmeraldError` and `From` impls
//! - [`types`] — 44+ `Ffi*` record structs
//! - [`converters`] — FFI enums with internal ↔ FFI conversions
//! - [`progress`] — `CancellationToken`, `FfiProgressCallback`
//! - [`engine`] — `EmeraldEngine` (main FFI object)

mod converters;
mod engine;
mod error;
mod progress;
mod selected_root;
mod smart_care;
mod storage_exclusions;
mod types;

#[cfg(test)]
mod app_store_folder_access_apfs_tests;

// Re-export everything so external consumers (lib.rs, tests) see a flat `ffi::*` namespace.
pub use converters::*;
pub use engine::*;
pub use error::*;
pub use progress::*;
pub use types::*;

// ─────────────────────────────────────────────
// Panic-safe FFI wrapper
// ─────────────────────────────────────────────

/// Extract a human-readable message from a panic payload.
fn extract_panic_message(panic: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = panic.downcast_ref::<String>() {
        s.clone()
    } else if let Some(s) = panic.downcast_ref::<&str>() {
        s.to_string()
    } else {
        "Unknown panic".to_string()
    }
}

/// Wrap an FFI-boundary closure in `catch_unwind` so Rust panics
/// never propagate into Swift (which would be undefined behaviour).
///
/// On panic the closure's result is replaced with
/// `Err(EmeraldError::InternalError { msg })`.
pub(crate) fn safe_call<F, T>(f: F) -> Result<T, EmeraldError>
where
    F: FnOnce() -> Result<T, EmeraldError> + std::panic::UnwindSafe,
{
    match std::panic::catch_unwind(f) {
        Ok(result) => result,
        Err(panic) => {
            let msg = extract_panic_message(&panic);
            tracing::error!("FFI panic caught: {}", msg);
            Err(EmeraldError::InternalError {
                msg: format!("Internal panic: {msg}"),
            })
        }
    }
}

/// Like `safe_call` but for infallible FFI functions.
/// On panic, returns the provided default value.
pub(crate) fn safe_call_or<F, T>(default: T, f: F) -> T
where
    F: FnOnce() -> T + std::panic::UnwindSafe,
{
    match std::panic::catch_unwind(f) {
        Ok(val) => val,
        Err(panic) => {
            let msg = extract_panic_message(&panic);
            tracing::error!("FFI panic caught (infallible): {}", msg);
            default
        }
    }
}

// ─────────────────────────────────────────────
// Test-only hooks (not part of the public API)
// ─────────────────────────────────────────────

/// Trigger a deliberate panic inside `safe_call` so integration tests can
/// verify the FFI panic boundary converts panics into
/// `EmeraldError::InternalError` rather than unwinding into Swift.
///
/// Variant mapping:
///   0 — `panic!` with a `String` payload (format args)
///   1 — `panic!` with a `&'static str` payload (string literal)
///   2 — `panic_any(i32)` with an arbitrary `Any + Send` payload
///   3 — no panic (control path)
///
/// This function is `#[doc(hidden)]` and intentionally carries a test-only
/// prefix — it is not part of the supported public API.
#[doc(hidden)]
pub fn _ffi_test_panic_trigger(variant: u8) -> Result<u32, EmeraldError> {
    safe_call(|| match variant {
        0 => panic!("ffi test panic from {}", "string"),
        1 => panic!("ffi test panic str literal"),
        2 => std::panic::panic_any(7i32),
        _ => Ok(42),
    })
}

/// Like `_ffi_test_panic_trigger` but exercises the infallible
/// `safe_call_or` path. On panic the caller receives `default`.
#[doc(hidden)]
pub fn _ffi_test_panic_trigger_infallible(panic: bool, default: u32) -> u32 {
    safe_call_or(default, || {
        assert!(!panic, "ffi infallible test panic");
        default.wrapping_add(1)
    })
}

// ─────────────────────────────────────────────
// Namespace free functions
// ─────────────────────────────────────────────

#[uniffi::export]
pub fn emerald_version() -> String {
    crate::VERSION.to_string()
}

#[uniffi::export]
pub fn emerald_app_name() -> String {
    crate::APP_NAME.to_string()
}

/// Turns on read-only verification for the rest of this process: every Trash, delete,
/// quarantine, restore and exclusion write is refused. It cannot be turned off.
#[uniffi::export]
pub fn lock_all_changes() {
    crate::cleaner::mutation_lock::lock();
}

#[cfg(all(test, not(feature = "app-store")))]
mod tests {
    use super::*;
    use std::sync::Arc;

    struct NoopStorageProgress;

    impl FfiProgressCallback for NoopStorageProgress {
        fn on_progress(&self, _progress: FfiProgressInfo) {}
    }

    #[test]
    fn ffi_policy_maps_every_feature_without_fallback() {
        use crate::cleaner::CleanupFeature as C;
        use FfiFeature as F;

        let cases = [
            (F::EmptyTrash, C::EmptyTrash),
            (F::FreeMemory, C::FreeMemory),
            (F::CleanBrokenPreferences, C::BrokenPreferences),
            (F::SystemJunkClean, C::SystemJunk),
            (F::MailAttachmentsClean, C::MailAttachments),
            (F::DuplicatesClean, C::Duplicates),
            (F::SimilarImagesClean, C::SimilarImages),
            (F::DownloadsClean, C::Downloads),
            (F::LargeOldFilesClean, C::LargeOldFiles),
            (F::SpaceLensDelete, C::SpaceLens),
            (F::DevJunkClean, C::DevJunk),
            (F::ScreenshotsClean, C::Screenshots),
            (F::InstallersClean, C::Installers),
            (F::IosBackupsClean, C::IosBackups),
            (F::UniversalBinariesThin, C::UniversalBinaries),
            (F::BrowserPrivacyClean, C::BrowserPrivacy),
            (F::PrivacyTracesClean, C::PrivacyTraces),
            (F::MalwareHandleThreat, C::Malware),
            (F::RealtimeProtection, C::RealtimeProtection),
            (F::SpeedActionExecute, C::SpeedAction),
            (F::StartupItemToggle, C::StartupItem),
            (F::SystemExtensionDeactivate, C::SystemExtension),
            (F::ExtensionRemove, C::Extension),
            (F::UninstallLeftovers, C::UninstallLeftovers),
            (F::AppReset, C::AppReset),
            (F::UpdaterBulkUpdate, C::Updater),
            (F::CloudEvict, C::CloudEvict),
            (F::ShredFiles, C::Shredder),
            (F::AiWorkspaceClean, C::AiWorkspace),
        ];

        let engine = EmeraldEngine::new();
        for (ffi, core) in cases {
            assert_eq!(ffi.cleanup_feature(), core, "mapping changed for {ffi:?}");
            let rendered = engine.deletion_policy(ffi);
            let expected = crate::cleaner::deletion_policy(core);
            assert_eq!(rendered.default_mode, expected.default_mode.into());
            assert_eq!(
                rendered.allowed_modes,
                expected
                    .allowed_modes
                    .iter()
                    .copied()
                    .map(FfiDeletionMode::from)
                    .collect::<Vec<_>>()
            );
            assert_eq!(
                rendered.requires_explicit_selection,
                expected.requires_explicit_selection
            );
            assert_eq!(
                rendered.requires_destructive_confirmation,
                expected.requires_destructive_confirmation
            );
        }
    }

    #[test]
    fn test_ffi_version() {
        let v = emerald_version();
        assert!(!v.is_empty());
        assert!(v.contains('.'));
    }

    #[test]
    fn test_ffi_app_name() {
        assert_eq!(emerald_app_name(), "Emerald Core");
    }

    #[test]
    #[ignore = "layer-b: reads current macOS CPU, memory, disk, and OS state"]
    fn test_ffi_engine_system_info() {
        let engine = EmeraldEngine::new();
        let info = engine.get_system_info().unwrap();
        assert!(info.memory_total > 0);
        assert!(!info.os_name.is_empty());
    }

    #[test]
    fn test_ffi_error_from_anyhow() {
        let err = anyhow::anyhow!("permission denied");
        let ffi_err: EmeraldError = err.into();
        assert!(matches!(ffi_err, EmeraldError::PermissionDenied { .. }));

        let err = anyhow::anyhow!("file not found");
        let ffi_err: EmeraldError = err.into();
        assert!(matches!(ffi_err, EmeraldError::NotFound { .. }));

        let err = anyhow::anyhow!("something else");
        let ffi_err: EmeraldError = err.into();
        assert!(matches!(ffi_err, EmeraldError::InternalError { .. }));
    }

    #[test]
    fn test_ffi_error_extended_patterns() {
        let err = anyhow::anyhow!("Access Denied for /Library/path");
        let ffi_err: EmeraldError = err.into();
        assert!(matches!(ffi_err, EmeraldError::PermissionDenied { .. }));

        let err = anyhow::anyhow!("path does not exist");
        let ffi_err: EmeraldError = err.into();
        assert!(matches!(ffi_err, EmeraldError::NotFound { .. }));

        let err = anyhow::anyhow!("operation not permitted");
        let ffi_err: EmeraldError = err.into();
        assert!(matches!(ffi_err, EmeraldError::PermissionDenied { .. }));
    }

    #[test]
    fn test_ffi_error_from_io_error() {
        let io_err = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "test");
        let anyhow_err: anyhow::Error = io_err.into();
        let ffi_err: EmeraldError = anyhow_err.into();
        assert!(matches!(ffi_err, EmeraldError::PermissionDenied { .. }));

        let io_err = std::io::Error::new(std::io::ErrorKind::NotFound, "test");
        let anyhow_err: anyhow::Error = io_err.into();
        let ffi_err: EmeraldError = anyhow_err.into();
        assert!(matches!(ffi_err, EmeraldError::NotFound { .. }));
    }

    #[test]
    fn test_ffi_scan_depth_conversion() {
        use crate::models::protection::ScanDepth;
        assert!(matches!(
            ScanDepth::from(FfiScanDepth::Quick),
            ScanDepth::Quick
        ));
        assert!(matches!(
            ScanDepth::from(FfiScanDepth::Normal),
            ScanDepth::Normal
        ));
        assert!(matches!(
            ScanDepth::from(FfiScanDepth::Deep),
            ScanDepth::Deep
        ));
    }

    #[test]
    fn test_ffi_cleanup_options_record() {
        let opts = FfiCleanupOptions {
            use_trash: true,
            secure_delete: false,
            force: false,
            dry_run: true,
        };
        assert!(opts.use_trash);
        assert!(opts.dry_run);
    }

    #[test]
    fn test_ffi_browser_enum_conversion() {
        let safari = FfiBrowser::Safari;
        let internal = safari.to_internal();
        assert_eq!(internal.name(), "Safari");

        let chrome = FfiBrowser::Chrome;
        let internal = chrome.to_internal();
        assert_eq!(internal.name(), "Chrome");
    }

    #[test]
    fn test_ffi_schedule_enum_conversion() {
        use crate::config::AutoCleanupSchedule;
        let daily = FfiAutoCleanupSchedule::Daily;
        let internal = daily.to_internal();
        assert!(matches!(internal, AutoCleanupSchedule::Daily));

        let weekly = FfiAutoCleanupSchedule::Weekly;
        let internal = weekly.to_internal();
        assert!(matches!(internal, AutoCleanupSchedule::Weekly));
    }

    #[test]
    fn test_ffi_cancellation_token() {
        let token = CancellationToken::new();
        assert!(!token.is_cancelled());
        token.cancel();
        assert!(token.is_cancelled());
    }

    #[test]
    fn test_ffi_cancellation_token_thread_safe() {
        let token = Arc::new(CancellationToken::new());
        let t2 = Arc::clone(&token);
        let handle = std::thread::spawn(move || {
            t2.cancel();
        });
        handle.join().unwrap();
        assert!(token.is_cancelled());
    }

    #[test]
    fn test_ffi_progress_info_record() {
        let info = FfiProgressInfo {
            current: 50,
            total: 100,
            message: "Scanning...".into(),
            percentage: 50.0,
        };
        assert_eq!(info.percentage, 50.0);
        assert_eq!(info.message, "Scanning...");
    }

    #[test]
    fn test_ffi_cloud_providers() {
        let engine = EmeraldEngine::new();
        let providers = engine.detect_cloud_providers();
        for p in &providers {
            assert!(!p.name.is_empty());
        }
    }

    #[test]
    fn test_ffi_scheduler_status() {
        let engine = EmeraldEngine::new();
        let status = engine.scheduler_status();
        assert!(!status.plist_path.is_empty());
    }

    #[test]
    #[ignore = "layer-b: reads current macOS network interfaces and reachability"]
    fn test_ffi_network_status() {
        let engine = EmeraldEngine::new();
        let status = engine.get_network_status().unwrap();
        assert!(!status.interfaces.is_empty());
    }

    #[test]
    #[ignore = "layer-b: invokes nettop and reads current process network usage"]
    fn test_ffi_top_network_processes() {
        let engine = EmeraldEngine::new();
        let procs = engine.get_top_network_processes(5);
        // Respects the limit and never panics (nettop may be unavailable in CI).
        assert!(procs.len() <= 5);
        for p in &procs {
            assert!(!p.name.is_empty(), "process name should be populated");
            // Display strings are always derived from the raw counters.
            assert!(!p.bytes_in_display.is_empty());
            assert!(!p.bytes_out_display.is_empty());
        }
    }

    #[test]
    fn test_ffi_top_network_processes_zero_limit() {
        let engine = EmeraldEngine::new();
        assert!(engine.get_top_network_processes(0).is_empty());
    }

    #[test]
    fn test_ffi_resource_consumers_zero_limit() {
        let engine = EmeraldEngine::new();
        let consumers = engine.get_resource_consumers(0);
        assert!(consumers.cpu.is_empty());
        assert!(consumers.memory.is_empty());
    }

    #[test]
    #[ignore = "layer-b: reads current macOS process CPU and memory state"]
    fn test_ffi_resource_consumers_are_bounded_and_sorted() {
        let engine = EmeraldEngine::new();
        let consumers = engine.get_resource_consumers(5);
        assert!(consumers.cpu.len() <= 5);
        assert!(consumers.memory.len() <= 5);
        assert!(consumers
            .cpu
            .windows(2)
            .all(|pair| pair[0].cpu_usage >= pair[1].cpu_usage));
        assert!(consumers
            .memory
            .windows(2)
            .all(|pair| pair[0].memory_bytes >= pair[1].memory_bytes));
    }

    #[test]
    #[ignore = "layer-b: reads current macOS network interface counters"]
    fn test_ffi_interface_traffic() {
        let engine = EmeraldEngine::new();
        // Loopback is filtered out; CI hosts may report zero interfaces, so we
        // only assert the call is panic-free and well-formed.
        for t in engine.get_interface_traffic() {
            assert!(!t.interface.is_empty());
            assert_ne!(t.interface, "lo0", "loopback must be excluded");
        }
    }

    #[test]
    #[ignore = "layer-b: reads current macOS battery hardware state"]
    fn test_ffi_battery_info() {
        let engine = EmeraldEngine::new();
        let result = engine.get_battery_info();
        if let Ok(info) = result {
            assert!(!info.health_rating.is_empty());
        }
    }

    #[test]
    fn test_ffi_realtime_config() {
        let engine = EmeraldEngine::new();
        let config = engine.realtime_default_config();
        assert_eq!(config.debounce_ttl_ms, 2000);
        assert_eq!(config.max_scans_per_sec, 50);
        assert_eq!(config.burst_capacity, 100);
        assert!(config.auto_quarantine);
    }

    #[test]
    fn test_ffi_check_updates() {
        let engine = EmeraldEngine::new();
        let result = engine.check_updates(false, false, false);
        assert_eq!(result.total_checked, 0);
    }

    #[test]
    #[ignore = "layer-b: reads current macOS health metrics for recommendations"]
    fn test_ffi_tips_report() {
        let engine = EmeraldEngine::new();
        let report = engine.get_tips_report().unwrap();
        // Health score is a 0–100 percentage.
        assert!(report.health_score <= 100);
        // Every surfaced tip carries a title and a priority bucket.
        for tip in &report.tips {
            assert!(!tip.title.is_empty());
            assert!(!tip.priority.is_empty());
        }
    }

    #[test]
    fn test_ffi_update_single_app_not_found() {
        let engine = EmeraldEngine::new();
        let result = engine.update_single_app(
            "NonexistentApp12345".to_string(),
            "Homebrew Cask".to_string(),
        );
        assert!(
            result.name.is_empty(),
            "caller input is not a safe app label"
        );
        assert_eq!(result.terminal, FfiUpdateTerminal::Failed);
        assert!(matches!(
            result.reason,
            Some(FfiUpdateReason::InvalidProviderAuthority | FfiUpdateReason::ProviderUnavailable)
        ));
    }

    #[test]
    fn test_ffi_updatable_app_has_path() {
        let engine = EmeraldEngine::new();
        let result = engine.check_updates(false, false, false);
        for app in &result.updatable_apps {
            assert!(!app.path.is_empty());
        }
    }

    #[test]
    fn test_ffi_scan_browsers() {
        let engine = EmeraldEngine::new();
        let result = engine.scan_browsers();
        if let Ok(browsers) = result {
            for b in &browsers {
                assert!(!b.browser_name.is_empty());
            }
        }
    }

    #[test]
    fn test_ffi_duplicate_scan_pre_cancelled_selected_root() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().join("Selected Folder");
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let token = CancellationToken::new();
        token.cancel();
        let result = engine.find_duplicates_selected_root(authority.authority_id, 0, &token);
        assert!(matches!(result, Err(EmeraldError::ScanFailed { .. })));
    }

    #[test]
    fn test_ffi_similar_images_pre_cancelled_selected_root() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().join("Selected Folder");
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let token = CancellationToken::new();
        token.cancel();
        let result =
            engine.scan_similar_images_selected_root(authority.authority_id, 10, 0, &token);
        assert!(matches!(result, Err(EmeraldError::ScanFailed { .. })));
    }

    #[test]
    fn test_ffi_record_structs_constructable() {
        let _browser = FfiBrowserData {
            browser_name: "Safari".into(),
            total_size: 1024,
            is_installed: true,
            data_paths: vec!["/tmp/test".into()],
            human_readable_size: "1 KB".into(),
        };
        let _cloud = FfiCloudScanResult {
            providers: vec![],
            total_cloud_size: 0,
            total_evictable_size: 0,
            total_large_files: 0,
            total_old_files: 0,
            scan_duration_ms: 0,
        };
        let _ext = FfiExtensionsScanResult {
            extensions: vec![],
            total_count: 0,
            total_size: 0,
            category_counts: vec![],
        };
        let _battery = FfiBatteryInfo {
            available: true,
            charge_percent: 85.0,
            is_charging: false,
            is_plugged_in: false,
            cycle_count: 200,
            max_cycle_count: 1000,
            design_capacity: 6000,
            max_capacity: 5500,
            health_percent: Some(91.6),
            temperature_celsius: Some(35.2),
            time_remaining_minutes: Some(300),
            condition: "Normal".into(),
            health_rating: "Excellent".into(),
        };
        let _net = FfiNetworkStatus {
            interfaces: vec![],
            internet_reachable: true,
            dns_servers: vec!["8.8.8.8".into()],
            gateway: None,
            quality_score: 80,
            quality_rating: "Good".into(),
        };
        let _realtime = FfiRealtimeStats {
            transport: FfiRealtimeTransport::Unavailable,
            lifecycle: FfiRealtimeLifecycle::Unknown,
            terminal: FfiRealtimeTerminal::NotRequested,
            reasons: vec![FfiRealtimeReason::TransportUnavailable],
            counters: None,
            queued_events: 0,
            dropped_events: 0,
        };
    }

    #[test]
    fn performance_v1_public_task_allowlist_has_exactly_two_typed_actions() {
        let actions = [
            FfiPerformanceTask::FlushDnsCache,
            FfiPerformanceTask::FreeUpMemory,
        ];
        assert_eq!(actions.len(), 2);
        assert_ne!(actions[0], actions[1]);

        assert_eq!(
            FfiPerformanceStatus::from(crate::speed::OptimizationStatus::TimedOut),
            FfiPerformanceStatus::TimedOut
        );
        assert_eq!(
            FfiPerformanceMeasurement::from(crate::speed::MeasurementStatus::Unmeasured),
            FfiPerformanceMeasurement::Unmeasured
        );
    }

    #[test]
    fn performance_v1_public_surface_excludes_legacy_speed_commands_and_results() {
        let engine = include_str!("engine.rs");
        let converters = include_str!("converters.rs");
        let types = include_str!("types.rs");

        for forbidden in ["pub fn run_speed_test", "pub fn execute_speed_action"] {
            assert!(
                !engine.contains(forbidden),
                "legacy public method remains: {forbidden}"
            );
        }
        assert!(!converters.contains("pub enum FfiSpeedAction"));
        assert!(!types.contains("pub struct FfiSpeedTestResult"));
        assert!(!types.contains("pub struct FfiOptimizationResult"));
    }

    #[test]
    fn app_store_downloads_surface_excludes_implicit_home_and_raw_paths() {
        let engine = include_str!("engine.rs");
        let types = include_str!("types.rs");

        let start = engine
            .find("pub fn scan_downloads_selected_root")
            .expect("selected Downloads scan method");
        let end = engine[start..]
            .find("pub fn scan_dev_junk")
            .map(|offset| start + offset)
            .expect("selected Downloads method boundary");
        let declaration = &engine[start..end];
        assert!(declaration.contains("callback: Box<dyn FfiProgressCallback>"));
        assert!(!engine.contains("pub fn scan_downloads(&self"));
        assert!(!types.contains("pub struct FfiDownloadItem"));
        assert!(!types.contains("pub struct FfiDownloadsScanResult"));
    }

    #[test]
    fn shipped_localizations_do_not_advertise_the_removed_speed_test() {
        for (locale, strings) in [
            (
                "de",
                include_str!(
                    "../../emerald-gui/EmeraldCore/Resources/de.lproj/Localizable.strings"
                ),
            ),
            (
                "en",
                include_str!(
                    "../../emerald-gui/EmeraldCore/Resources/en.lproj/Localizable.strings"
                ),
            ),
            (
                "es",
                include_str!(
                    "../../emerald-gui/EmeraldCore/Resources/es.lproj/Localizable.strings"
                ),
            ),
            (
                "fr",
                include_str!(
                    "../../emerald-gui/EmeraldCore/Resources/fr.lproj/Localizable.strings"
                ),
            ),
            (
                "ja",
                include_str!(
                    "../../emerald-gui/EmeraldCore/Resources/ja.lproj/Localizable.strings"
                ),
            ),
            (
                "ko",
                include_str!(
                    "../../emerald-gui/EmeraldCore/Resources/ko.lproj/Localizable.strings"
                ),
            ),
            (
                "zh-Hans",
                include_str!(
                    "../../emerald-gui/EmeraldCore/Resources/zh-Hans.lproj/Localizable.strings"
                ),
            ),
        ] {
            for forbidden in [
                "\"Speed Test\" =",
                "\"menubar.action.speedTest\"",
                "\"menubar.error.speedTest\"",
            ] {
                assert!(
                    !strings.contains(forbidden),
                    "{locale} still ships removed Performance claim {forbidden}"
                );
            }
        }
    }

    #[test]
    fn official_swift_binding_outputs_are_all_current_and_whitespace_clean() {
        let root_swift = include_str!("../../bindings/swift/emerald_core.swift");
        let package_swift = include_str!(
            "../../emerald-gui/Packages/EmeraldRustFFI/Sources/EmeraldRustFFI/emerald_core.swift"
        );
        let root_header = include_str!("../../bindings/swift/emerald_coreFFI.h");
        let package_include_header =
            include_str!("../../emerald-gui/Packages/EmeraldRustFFI/include/emerald_coreFFI.h");
        let package_source_header = include_str!(
            "../../emerald-gui/Packages/EmeraldRustFFI/Sources/EmeraldRustFFI/emerald_coreFFI.h"
        );

        assert_eq!(root_swift, package_swift, "Swift binding copies diverged");
        assert_eq!(
            root_header, package_include_header,
            "public headers diverged"
        );
        assert_eq!(
            root_header, package_source_header,
            "tracked source header is stale"
        );
        for (name, generated) in [("Swift", root_swift), ("header", root_header)] {
            assert!(
                generated
                    .lines()
                    .all(|line| !line.ends_with(' ') && !line.ends_with('\t')),
                "{name} binding contains trailing whitespace"
            );
        }
    }

    #[test]
    fn test_ffi_quarantine_action_enum_conversion() {
        use crate::protection::quarantine::QuarantineAction;
        assert!(matches!(
            FfiQuarantineAction::Quarantine.to_internal(),
            QuarantineAction::Quarantine
        ));
        assert!(matches!(
            FfiQuarantineAction::MoveToTrash.to_internal(),
            QuarantineAction::MoveToTrash
        ));
        assert!(matches!(
            FfiQuarantineAction::Delete.to_internal(),
            QuarantineAction::Delete
        ));
    }

    #[test]
    fn test_ffi_disk_usage_entry_record() {
        let entry = FfiDiskUsageEntry {
            node_id: "a".repeat(48),
            display_name: "Documents".into(),
            shared_content: None,
            location_label: "Selected Folder".into(),
            size: 1_000_000,
            file_count: 50,
            folder_count: 10,
            depth: 0,
            kind: FfiStorageEntryKind::Folder,
            category: FfiStorageCategory::Documents,
            removable: true,
        };
        assert_eq!(entry.depth, 0);
        assert_eq!(entry.file_count, 50);
    }

    #[test]
    fn test_ffi_disk_analysis_result_record() {
        let result = FfiDiskAnalysisResult {
            current_node_id: "b".repeat(48),
            current_label: "Selected Folder".into(),
            review_id: "d".repeat(48),
            entries: vec![FfiDiskUsageEntry {
                node_id: "c".repeat(48),
                display_name: "Documents".into(),
                shared_content: None,
                location_label: "Selected Folder".into(),
                size: 500,
                file_count: 5,
                folder_count: 1,
                depth: 0,
                kind: FfiStorageEntryKind::Folder,
                category: FfiStorageCategory::Documents,
                removable: true,
            }],
            total_size: 500,
            total_files: 5,
            total_folders: 1,
            category_summaries: vec![FfiStorageCategorySummary {
                category: FfiStorageCategory::Documents,
                bytes: 500,
                file_count: 5,
            }],
            coverage: FfiStorageCoverage {
                terminal: FfiScanTerminal::Completed,
                issue_reasons: Vec::new(),
                reviewed_entries: 6,
                unavailable_entries: 0,
                skipped_entries: 0,
                consent_guarded_entries: 0,
            },
        };
        assert_eq!(result.entries.len(), 1);
        assert_eq!(result.total_size, 500);
    }

    #[test]
    fn public_ffi_records_do_not_expose_raw_selected_root_paths() {
        let temp = tempfile::Builder::new()
            .prefix("private-selected-storage-")
            .tempdir()
            .unwrap();
        std::fs::write(temp.path().join("private-clip.mov"), b"fixture").unwrap();
        let root = temp.path().canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let authority_id = authority.authority_id.clone();

        let result = engine
            .analyze_selected_root(
                authority.authority_id,
                None,
                None,
                2,
                Box::new(NoopStorageProgress),
                &CancellationToken::new(),
            )
            .unwrap();

        assert_eq!(result.review_id.len(), 48);
        assert_eq!(result.current_node_id.len(), 48);
        assert!(result.entries.iter().all(|entry| entry.node_id.len() == 48));
        let public_debug = format!("{result:?}");
        assert!(!public_debug.contains(root.to_string_lossy().as_ref()));
        assert!(!public_debug.contains(&authority_id));
    }

    #[test]
    fn public_storage_action_results_are_path_free() {
        let result = FfiStorageItemActionResult {
            terminal: FfiStorageItemActionTerminal::Rejected,
            reason: FfiStorageItemActionReason::IdentityChanged,
        };

        let public = format!("{result:?}");
        assert!(!public.contains("/private/selected-root/private-preview.txt"));
        assert!(!public.contains("private-preview.txt"));
    }

    #[test]
    fn test_ffi_shred_result_record() {
        let result = FfiShredResult {
            files_shredded: 3,
            errors: vec!["test error".into()],
        };
        assert_eq!(result.files_shredded, 3);
        assert_eq!(result.errors.len(), 1);
    }

    #[test]
    fn test_ffi_large_file_record() {
        let f = FfiLargeFile {
            candidate_id: "d".repeat(48),
            display_name: "movie.mp4".into(),
            location_label: "Selected Folder".into(),
            size: 2_000_000_000,
            age_days: 400,
            relative_location: "Movies".into(),
            hard_linked: false,
            model_source: String::new(),
            app_managed: false,
        };
        assert_eq!(f.age_days, 400);
        assert_eq!(f.size, 2_000_000_000);
    }

    #[test]
    fn test_ffi_mail_attachment_record() {
        let a = FfiMailAttachment {
            path: "/Users/test/Library/Mail/attachment.pdf".into(),
            size: 5_000_000,
            subject: Some("Invoice".into()),
            date: Some("2024-01-15 10:30".into()),
            recoverability: "Recoverable, unmodified copy".into(),
            is_safe_to_delete: true,
        };
        assert_eq!(a.subject, Some("Invoice".into()));
    }

    #[test]
    fn test_ffi_quarantine_result_record() {
        let r = FfiQuarantineResult {
            finding_id: "opaque".into(),
            threat_family: "test.malware".into(),
            action: FfiQuarantineAction::Quarantine,
            terminal: FfiQuarantineTerminal::Completed,
            success: true,
            reason: None,
        };
        assert!(r.success);
        assert_eq!(r.threat_family, "test.malware");
    }

    #[test]
    fn test_ffi_uninstall_result_record() {
        let r = FfiUninstallResult {
            inventory_id: "opaque".into(),
            app_name: "TestApp".into(),
            bytes_freed: 50_000_000,
            leftovers_found: 5,
            app_bundle_removed: true,
        };
        assert_eq!(r.app_name, "TestApp");
    }

    #[test]
    fn test_ffi_smart_scan_result_record() {
        let r = FfiSmartScanResult {
            run_token: "opaque-token".into(),
            review_items: vec![],
            follow_up_actions: vec![],
            default_selected_logical_bytes: 0,
            reviewable_logical_bytes: 0,
            excluded_count: 0,
            junk_total_space: 100,
            mail_attachment_count: 5,
            mail_attachment_size: 50,
            trash_size: 200,
            browser_data_size: 300,
            threats_found: 0,
            files_scanned: 1000,
            protection_status: FfiProtectionStatus::Clean,
            speed_score: 85,
            speed_recommendations: vec![],
            total_apps: 50,
            outdated_apps: 3,
            unused_apps: 4,
            updatable_apps: 2,
            apps_total_size: 10_000_000,
            duplicate_groups: 1,
            duplicate_wasted: 500,
            large_files_count: 2,
            old_files_count: 3,
            similar_image_groups: 0,
            downloads_items_count: 10,
            downloads_size: 1000,
            total_recoverable: 650,
            scan_duration_ms: 5000,
            warnings: vec![],
        };
        assert_eq!(r.speed_score, 85);
    }

    #[test]
    fn test_ffi_smart_scan_rejects_a_pre_cancelled_token() {
        let engine = EmeraldEngine::new();
        let token = CancellationToken::new();
        token.cancel();

        let error = engine
            .smart_scan_cancellable(&token)
            .expect_err("a cancelled Smart Care operation must not start filesystem scans");

        assert!(
            error.to_string().to_lowercase().contains("cancel"),
            "cancellation should remain distinguishable at the FFI boundary"
        );
    }
}
