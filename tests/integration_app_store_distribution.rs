use plist::Value;
use std::ffi::OsStr;
use std::fs;
use std::process::Command;
use walkdir::WalkDir;

fn entitlements() -> plist::Dictionary {
    Value::from_file("emerald-gui/EmeraldCore/Resources/EmeraldCore.entitlements")
        .expect("App Store entitlements must be a readable plist")
        .into_dictionary()
        .expect("App Store entitlements root must be a dictionary")
}

#[test]
fn app_store_entitlements_are_minimal_and_sandboxed() {
    let entitlements = entitlements();

    assert_eq!(
        entitlements
            .get("com.apple.security.app-sandbox")
            .and_then(Value::as_boolean),
        Some(true),
        "Mac App Store builds must enable App Sandbox"
    );
    assert_eq!(
        entitlements
            .get("com.apple.security.files.user-selected.read-write")
            .and_then(Value::as_boolean),
        Some(true),
        "App Store scans require user-selected read/write access"
    );
    assert_eq!(
        entitlements
            .get("com.apple.security.files.bookmarks.app-scope")
            .and_then(Value::as_boolean),
        Some(true),
        "Phase 2 persistent folder grants require app-scoped bookmarks"
    );

    assert_eq!(
        entitlements
            .get("com.apple.security.network.client")
            .and_then(Value::as_boolean),
        Some(true),
        "Project Security's consented OSV.dev lookup needs outgoing connections"
    );
    let mut keys: Vec<&str> = entitlements.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "com.apple.security.app-sandbox",
            "com.apple.security.files.bookmarks.app-scope",
            "com.apple.security.files.user-selected.read-write",
            "com.apple.security.network.client",
        ],
        "App Store entitlements are exactly these four"
    );

    assert!(
        !entitlements.contains_key("keychain-access-groups"),
        "App Store entitlement is not justified: keychain-access-groups"
    );
}

#[test]
fn app_store_privacy_manifest_matches_local_processing_contract() {
    let manifest = Value::from_file("emerald-gui/EmeraldCore/Resources/PrivacyInfo.xcprivacy")
        .expect("App Store target must bundle a valid PrivacyInfo.xcprivacy")
        .into_dictionary()
        .expect("privacy manifest root must be a dictionary");

    assert_eq!(
        manifest
            .get("NSPrivacyTracking")
            .and_then(Value::as_boolean),
        Some(false),
        "the current App Store product does not track people"
    );
    assert_eq!(
        manifest
            .get("NSPrivacyTrackingDomains")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(0),
        "tracking domains must stay empty while tracking is disabled"
    );
    assert_eq!(
        manifest
            .get("NSPrivacyCollectedDataTypes")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(0),
        "the current product processes scan results on-device and collects no data"
    );

    let accessed = manifest
        .get("NSPrivacyAccessedAPITypes")
        .and_then(Value::as_array)
        .expect("required-reason API inventory must be present");
    let mut inventory = std::collections::BTreeMap::<String, Vec<String>>::new();
    for item in accessed {
        let item = item
            .as_dictionary()
            .expect("each accessed API entry must be a dictionary");
        let category = item
            .get("NSPrivacyAccessedAPIType")
            .and_then(Value::as_string)
            .expect("accessed API entry must name a category")
            .to_owned();
        let reasons = item
            .get("NSPrivacyAccessedAPITypeReasons")
            .and_then(Value::as_array)
            .expect("accessed API entry must include approved reasons")
            .iter()
            .map(|reason| {
                reason
                    .as_string()
                    .expect("approved reason must be a string")
                    .to_owned()
            })
            .collect();
        assert!(
            inventory.insert(category.clone(), reasons).is_none(),
            "privacy manifest repeats API category {category}"
        );
    }

    assert_eq!(
        inventory,
        std::collections::BTreeMap::from([
            (
                "NSPrivacyAccessedAPICategoryDiskSpace".to_owned(),
                vec!["85F4.1".to_owned()],
            ),
            (
                "NSPrivacyAccessedAPICategoryFileTimestamp".to_owned(),
                vec![
                    "C617.1".to_owned(),
                    "DDA9.1".to_owned(),
                    "3B52.1".to_owned(),
                ],
            ),
            (
                "NSPrivacyAccessedAPICategorySystemBootTime".to_owned(),
                vec!["35F9.1".to_owned()],
            ),
            (
                "NSPrivacyAccessedAPICategoryUserDefaults".to_owned(),
                vec!["CA92.1".to_owned()],
            ),
        ])
    );
}

#[test]
fn app_store_onboarding_is_optional_permission_and_product_truth() {
    let onboarding =
        fs::read_to_string("emerald-gui/EmeraldCore/Features/Onboarding/OnboardingView.swift")
            .expect("OnboardingView.swift must be readable");
    let app = fs::read_to_string("emerald-gui/EmeraldCore/App/EmeraldCoreApp.swift")
        .expect("EmeraldCoreApp.swift must be readable");
    let delegate = fs::read_to_string("emerald-gui/EmeraldCore/App/AppDelegate.swift")
        .expect("AppDelegate.swift must be readable");

    assert!(
        app.contains("struct MainWindowRootView")
            && app.contains("OnboardingView {")
            && app.contains("-uiTestShowOnboarding")
            && delegate.contains("rootView: MainWindowRootView(appState: appState)"),
        "declared and fallback windows must share the onboarding-aware root view"
    );

    for required in [
        "case welcome",
        "case privacy",
        "case ready",
        "onboarding.privacy.local.title",
        "onboarding.privacy.folder.title",
        "onboarding.privacy.review.title",
        "onboarding.menuBar.toggle",
    ] {
        assert!(
            onboarding.contains(required),
            "onboarding omits product-truth contract {required:?}"
        );
    }
    for forbidden in [
        "requestFolderAccess(",
        "NSOpenPanel",
        "Privacy_AllFiles",
        "Privacy_Accessibility",
    ] {
        assert!(
            !onboarding.contains(forbidden),
            "onboarding must finish without permission request {forbidden:?}"
        );
    }

    for entry in WalkDir::new("emerald-gui/EmeraldCore/Resources") {
        let entry = entry.expect("localization tree must be readable");
        let path = entry.path();
        // UI keys live in each language's Localizable.strings; Explanations.strings holds only
        // the bundled Purge cache explanations.
        if !entry.file_type().is_file()
            || path.file_name() != Some(OsStr::new("Localizable.strings"))
        {
            continue;
        }
        let localized = fs::read_to_string(path)
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
        for required in [
            "\"onboarding.privacy.local.title\"",
            "\"onboarding.privacy.folder.title\"",
            "\"onboarding.privacy.review.title\"",
            "\"onboarding.menuBar.toggle\"",
            "\"settings.permissions.savedAccess\"",
            "\"settings.permissions.noAccessNeeded\"",
        ] {
            assert!(
                localized.contains(required),
                "{} omits required onboarding/privacy key {required}",
                path.display()
            );
        }
        for forbidden in [
            "system optimizer for macOS",
            "Optimize startup & performance",
            "optimize your Mac",
        ] {
            assert!(
                !localized.contains(forbidden),
                "{} retains unsupported onboarding claim {forbidden:?}",
                path.display()
            );
        }
    }
}

#[test]
fn app_store_visual_accessibility_matrix_covers_every_v1_workspace() {
    let ui_tests =
        fs::read_to_string("emerald-gui/EmeraldCoreUITests/EmeraldCoreLaunchTests.swift")
            .expect("EmeraldCoreLaunchTests.swift must be readable");
    let app = fs::read_to_string("emerald-gui/EmeraldCore/App/EmeraldCoreApp.swift")
        .expect("EmeraldCoreApp.swift must be readable");
    let motion = fs::read_to_string("emerald-gui/EmeraldCore/Components/MotionAware.swift")
        .expect("MotionAware.swift must be readable");

    for required in [
        "final class ProductAccessibilityMatrixUITests",
        "testMatrixDarkAt1280x800",
        "testMatrixLightAt1280x800",
        "testMatrixDarkAt1100x720",
        "testMatrixWithReducedMotion",
        "matrix-malware",
        "matrix-applications",
        "matrix-performance",
        "matrix-storage",
        "matrix-duplicates",
        "matrix-similar-images",
    ] {
        assert!(
            ui_tests.contains(required),
            "visual/accessibility matrix omits {required:?}"
        );
    }

    for required in [
        "-uiTestReduceMotion",
        "uiTestMotionOverride",
        ".environment(\\.emeraldReduceMotion, true)",
        "#if DEBUG",
    ] {
        assert!(
            app.contains(required),
            "main root omits DEBUG-safe accessibility override {required:?}"
        );
    }

    assert!(
        motion.contains("accessibilityReduceMotion || self[EmeraldReduceMotionOverrideKey.self]")
            && motion.contains("@Environment(\\.emeraldReduceMotion)"),
        "motion consumers must preserve the live system preference while allowing the DEBUG override"
    );
    assert!(
        !app.contains(".environment(\\.accessibilityReduceMotion"),
        "the read-only system environment value must never be overwritten"
    );
    assert!(
        !app.contains("uiTestAccessibilityText") && !app.contains("dynamicTypeSize"),
        "macOS dynamicTypeSize must not be presented as Larger Text proof"
    );
}

#[test]
fn the_free_app_ships_no_commerce_source() {
    for removed in [
        "emerald-gui/EmeraldCore/Components/Gating/GatingComponents.swift",
        "emerald-gui/EmeraldCore/Components/Gating/UpgradeSheet.swift",
        "emerald-gui/EmeraldCore/Features/License/LicenseView.swift",
    ] {
        assert!(
            !std::path::Path::new(removed).exists(),
            "commerce source came back: {removed}"
        );
    }

    for path in [
        "emerald-gui/EmeraldCore/App/EmeraldCoreApp.swift",
        "emerald-gui/EmeraldCore/App/AppDelegate.swift",
        "emerald-gui/EmeraldCore/Navigation/ContentView.swift",
        "emerald-gui/EmeraldCore/Features/Settings/SettingsView.swift",
    ] {
        let source = fs::read_to_string(path)
            .unwrap_or_else(|error| panic!("failed to read {path}: {error}"));
        for forbidden in [
            "import StoreKit",
            "Product.products(",
            ".purchase()",
            "UpgradeSheet",
            "LicenseView",
            "emerald-core.com/pricing",
        ] {
            assert!(
                !source.contains(forbidden),
                "{path} exposes undecided commerce marker {forbidden:?}"
            );
        }
    }

    let verifier = fs::read_to_string("emerald-gui/Scripts/verify_app_store_archive.sh")
        .expect("App Store artifact verifier must be readable");
    assert!(
        verifier.contains("emerald-core.com/pricing"),
        "artifact verifier must reject the legacy external checkout marker"
    );
}

#[test]
fn app_store_xcode_graph_has_no_direct_distribution_products() {
    let project = fs::read_to_string("emerald-gui/project.yml")
        .expect("emerald-gui/project.yml must be readable");

    for forbidden in [
        "EmeraldPerformanceHelper",
        "EmeraldProtectionAgent",
        "Library/LaunchDaemons",
        "Library/LaunchAgents",
        "Developer ID Application",
        "INFOPLIST_KEY_SUPublicEDKey",
        "INFOPLIST_KEY_NSAppleEventsUsageDescription",
        "INFOPLIST_KEY_NSSystemAdministrationUsageDescription",
        "INFOPLIST_KEY_NSLocationWhenInUseUsageDescription",
    ] {
        assert!(
            !project.contains(forbidden),
            "forbidden App Store graph entry: {forbidden}"
        );
    }

    for required in [
        "PRODUCT_BUNDLE_IDENTIFIER: com.emeraldcore.app",
        "PRODUCT_NAME: Emerald Core",
        "MACOSX_DEPLOYMENT_TARGET: \"14.0\"",
        "ARCHS: \"arm64 x86_64\"",
        "CODE_SIGN_IDENTITY: \"Apple Distribution\"",
        "CODE_SIGN_STYLE: Automatic",
        "ENABLE_HARDENED_RUNTIME: YES",
    ] {
        assert!(
            project.contains(required),
            "missing App Store product setting: {required}"
        );
    }
}

#[test]
fn swift_production_does_not_infer_the_distribution_channel() {
    let root = "emerald-gui/EmeraldCore";
    let forbidden = [
        "distributionCapabilities.channel == .appStore",
        "distributionCapabilities.channel != .appStore",
        "distributionChannel == .appStore",
        "distributionChannel != .appStore",
        "ProcessInfo.processInfo.environment[\"EMERALD_DISTRIBUTION",
        "UserDefaults.standard.string(forKey: \"distributionChannel\")",
        "isAppStoreBuild",
        "isMacAppStoreDistribution",
    ];

    for entry in WalkDir::new(root) {
        let entry = entry.expect("App Store Swift source tree must be readable");
        let path = entry.path();
        if !entry.file_type().is_file() || path.extension() != Some(OsStr::new("swift")) {
            continue;
        }
        if path.file_name() == Some(OsStr::new("DistributionCapabilities.swift")) {
            continue;
        }

        let source = fs::read_to_string(path)
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
        for marker in forbidden {
            assert!(
                !source.contains(marker),
                "{} infers the distribution channel with forbidden marker {marker:?}; consume DistributionCapabilities instead",
                path.display()
            );
        }
    }
}

#[test]
fn app_store_folder_access_has_one_picker_and_no_global_full_disk_access_prompt() {
    let root = "emerald-gui/EmeraldCore";
    let forbidden_permission_markers = [
        "Privacy_AllFiles",
        "Privacy_Accessibility",
        "hasFullDiskAccess",
        "hasAccessibilityAccess",
        "case fullDiskAccess",
        "case accessibility",
    ];

    for entry in WalkDir::new(root) {
        let entry = entry.expect("App Store Swift source tree must be readable");
        let path = entry.path();
        if !entry.file_type().is_file() || path.extension() != Some(OsStr::new("swift")) {
            continue;
        }
        let path_text = path.to_string_lossy();
        if path_text.contains("Features/Files/Shredder") {
            continue;
        }

        let source = fs::read_to_string(path)
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
        // The user approved this one optional U2 settings handoff on 2026-09-17.
        // It is not onboarding, scan authority, or established Trash support.
        // Keep checking this file too; do not exempt its other permission code.
        let checked_source = if path.ends_with("Features/Cleanup/TrashAccessViewModel.swift") {
            let approved_url =
                "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";
            assert_eq!(source.matches(approved_url).count(), 1);
            source.replace(approved_url, "")
        } else {
            source.clone()
        };
        for marker in forbidden_permission_markers {
            assert!(
                !checked_source.contains(marker),
                "{} retains Direct Distribution permission marker {marker:?}",
                path.display()
            );
        }

        if path.file_name() != Some(OsStr::new("OpenPanelFolderPicker.swift")) {
            assert!(
                !source.contains("NSOpenPanel()"),
                "{} constructs NSOpenPanel outside the single folder picker boundary",
                path.display()
            );
        }
    }

    let resource_root = "emerald-gui/EmeraldCore/Resources";
    let forbidden_localization_keys = [
        "\"onboarding.step.fullDiskAccess\"",
        "\"onboarding.step.accessibility\"",
        "\"permission.fda.",
        "\"permission.accessibility.",
        "\"settings.permissions.fullDisk\"",
        "\"settings.permissions.accessibility\"",
    ];

    for entry in WalkDir::new(resource_root) {
        let entry = entry.expect("App Store localization tree must be readable");
        let path = entry.path();
        if !entry.file_type().is_file() || path.extension() != Some(OsStr::new("strings")) {
            continue;
        }

        let localized = fs::read_to_string(path)
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
        for marker in forbidden_localization_keys {
            assert!(
                !localized.contains(marker),
                "{} retains obsolete App Store permission claim {marker:?}",
                path.display()
            );
        }
    }

    let settings =
        fs::read_to_string("emerald-gui/EmeraldCore/Features/Settings/SettingsView.swift")
            .expect("SettingsView.swift must be readable");
    for required in [
        "folderAccess.explanation",
        "folderAccess.scope",
        "folderAccess.deletion",
        "folderAccess.revoke.explanation",
        "requestFolder(replacingGrantID: grant.id)",
    ] {
        assert!(
            settings.contains(required),
            "folder access settings omit required disclosure/action {required:?}"
        );
    }
}

#[test]
fn optional_trash_settings_handoff_does_not_establish_shipping_support() {
    let manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string("verification/app_store_v1_scope.json").unwrap())
            .unwrap();
    let trash = manifest["features"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == "trash-bins")
        .unwrap();
    assert_eq!(trash["state"], "blocked");
    let reason = trash["reason"].as_str().unwrap();
    for boundary in ["PARTIAL", "NOT OBSERVED", "NOT ESTABLISHED", "deferred"] {
        assert!(reason.contains(boundary), "U2 boundary missing: {boundary}");
    }
}

#[test]
fn release_scope_preserves_bounded_evidence_and_deferred_online_feed() {
    let manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string("verification/app_store_v1_scope.json").unwrap())
            .unwrap();
    let features = manifest["features"].as_array().unwrap();
    for (id, evidence) in [
        ("malware-removal", "48"),
        ("similar-images", "12"),
        ("malware-feed", "deferred by user decision"),
    ] {
        let feature = features.iter().find(|entry| entry["id"] == id).unwrap();
        assert_eq!(
            feature["state"], "blocked",
            "bounded evidence is not shipping approval"
        );
        let reason = feature["reason"].as_str().unwrap();
        assert!(
            reason.contains(evidence),
            "{id} omits established scope: {evidence}"
        );
        assert!(!reason.contains("blocked on signed bounded data-only feed"));
        assert!(!reason.contains("broader independent photo-corpus review"));
    }
}

#[test]
fn app_store_content_view_cannot_construct_deferred_feature_views() {
    let content = fs::read_to_string("emerald-gui/EmeraldCore/Navigation/ContentView.swift")
        .expect("ContentView.swift must be readable");

    for forbidden in [
        "SmartCareView()",
        "BrokenLoginItemsView()",
        "UniversalBinariesView()",
        "RealtimeProtectionView()",
        "PrivacyView()",
        "PrivacyTracesView()",
        "SpeedView()",
        "MaintenanceView()",
        "ActivityLogView()",
        "ApplicationsView(initialTab: .extensions)",
        "SystemExtensionsView()",
        "ShredderView()",
        "CloudCleanupView()",
        "IosBackupsView()",
    ] {
        assert!(
            !content.contains(forbidden),
            "App Store ContentView still constructs deferred feature: {forbidden}"
        );
    }
}

#[test]
fn deferred_mutation_entry_points_check_authority_before_legacy_work() {
    let source = fs::read_to_string("src/ffi/engine.rs").unwrap();
    for (method, feature) in [
        ("clean_browser", "BrowserPrivacyClean"),
        ("clean_browser_with_options", "BrowserPrivacyClean"),
        ("quit_browser_for_clean", "BrowserPrivacyClean"),
        ("clean_privacy_traces", "PrivacyTracesClean"),
        ("remove_extension", "ExtensionRemove"),
    ] {
        let declaration = source.split(&format!("pub fn {method}(")).nth(1).unwrap();
        let body = declaration.split_once('{').unwrap().1.trim_start();
        assert!(
            body.starts_with(&format!(
                "Self::require_legacy_cleanup_authority(FfiFeature::{feature})?;"
            )),
            "{method} must reject App Store authority before home discovery or side effects"
        );
    }
    let declaration = source.split("pub fn evict_icloud_files(").nth(1).unwrap();
    assert!(declaration
        .split_once('{')
        .unwrap()
        .1
        .trim_start()
        .starts_with(
            "if let Err(e) = Self::require_legacy_cleanup_authority(FfiFeature::CloudEvict)"
        ));
}

#[test]
fn selected_review_routes_observe_same_id_bookmark_replacement() {
    let paths = [
        "emerald-gui/EmeraldCore/Features/Cleanup/SystemJunkView.swift",
        "emerald-gui/EmeraldCore/Features/Cleanup/DevJunkView.swift",
        "emerald-gui/EmeraldCore/Features/Cleanup/MailAttachmentsView.swift",
        "emerald-gui/EmeraldCore/Features/Files/SimilarImagesView.swift",
        "emerald-gui/EmeraldCore/Features/Protection/MalwareRemovalView.swift",
    ];
    let missing: Vec<_> = paths
        .into_iter()
        .filter(|path| {
            !fs::read_to_string(path)
                .unwrap()
                .contains("appState.folderAccessReplacementRevision")
        })
        .collect();
    assert!(
        missing.is_empty(),
        "same-ID bookmark replacement is not connected: {missing:?}"
    );
}

#[test]
fn app_store_swift_source_has_no_helper_or_persistent_agent_registration() {
    let root = "emerald-gui/EmeraldCore";
    let forbidden = [
        "PerformanceHelperRegistration",
        "ProtectionAgentRegistration",
        "SMAppService.daemon",
        "SMAppService.agent",
        "com.emeraldcore.performance-helper",
        "com.emeraldcore.protection-agent",
    ];

    for entry in WalkDir::new(root) {
        let entry = entry.expect("App Store Swift source tree must be readable");
        let path = entry.path();
        if !entry.file_type().is_file() || path.extension() != Some(OsStr::new("swift")) {
            continue;
        }

        let source = fs::read_to_string(path)
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
        for marker in forbidden {
            assert!(
                !source.contains(marker),
                "{} retains forbidden helper/agent registration marker {marker:?}",
                path.display()
            );
        }
    }

    let bridge = fs::read_to_string("emerald-gui/EmeraldCore/Core/EmeraldBridge.swift")
        .expect("EmeraldBridge.swift must be readable");
    for forbidden in [
        "engine.executePerformanceTask",
        "engine.startRealtimeProtection",
        "engine.stopRealtimeProtection",
        "engine.getRealtimeEventPage",
        "engine.clearRealtimeEvents",
    ] {
        assert!(
            !bridge.contains(forbidden),
            "App Store bridge can still invoke forbidden engine method {forbidden:?}"
        );
    }

    for path in [
        "emerald-gui/EmeraldCore/Core/EmeraldServiceProtocol.swift",
        "emerald-gui/EmeraldCore/Core/EmeraldBridge.swift",
        "emerald-gui/EmeraldCore/Features/Applications/ApplicationsViewModel.swift",
        "emerald-gui/EmeraldCore/Features/Applications/UpdaterView.swift",
        "emerald-gui/EmeraldCore/Features/MenuBar/MenuBarViewModel.swift",
        "emerald-gui/EmeraldCore/Features/Speed/StartupItemsView.swift",
        "emerald-gui/EmeraldCore/Features/Speed/StartupItemRow.swift",
    ] {
        let source = fs::read_to_string(path)
            .unwrap_or_else(|error| panic!("failed to read {path}: {error}"));
        for forbidden in [
            "updateSingleApp(",
            "updateAllApps(",
            "executePerformanceTask(",
            "startRealtimeProtection(",
            "stopRealtimeProtection(",
            "getRealtimeStats(",
            "getRealtimeEventPage(",
            "clearRealtimeEvents(",
            "getLicenseInfo(",
            "toggleStartupItem(",
        ] {
            assert!(
                !source.contains(forbidden),
                "{path} retains forbidden App Store callability marker {forbidden:?}"
            );
        }
    }

    let menu = fs::read_to_string("emerald-gui/EmeraldCore/Features/MenuBar/MenuBarView.swift")
        .expect("MenuBarView.swift must be readable");
    for forbidden in [
        "viewModel.freeMemory",
        "viewModel.flushDnsCache",
        "viewModel.toggleRealtime",
    ] {
        assert!(
            !menu.contains(forbidden),
            "App Store menu retains privileged action {forbidden:?}"
        );
    }
}

#[test]
fn swift_checks_for_updates_only_on_click_and_never_updates_itself() {
    // User decision 2026-12-14 (release on GitHub): "Check for Updates" compares the version with
    // GitHub's latest release when clicked and offers the releases page. Nothing is downloaded or
    // installed, and nothing checks on its own (at launch, on a timer, in the background).
    let read = |path: &str| {
        fs::read_to_string(path).unwrap_or_else(|error| panic!("failed to read {path}: {error}"))
    };
    let app_delegate = read("emerald-gui/EmeraldCore/App/AppDelegate.swift");
    let about = read("emerald-gui/EmeraldCore/App/AboutView.swift");
    let verifier = read("emerald-gui/Scripts/verify_app_store_archive.sh");

    assert!(
        !app_delegate.contains("UpdateChecker"),
        "AppDelegate.swift must not check for updates at launch"
    );
    for (path, source) in [
        (
            "EmeraldCoreApp.swift",
            read("emerald-gui/EmeraldCore/App/EmeraldCoreApp.swift"),
        ),
        (
            "SettingsView.swift",
            read("emerald-gui/EmeraldCore/Features/Settings/SettingsView.swift"),
        ),
        ("AboutView.swift", about.clone()),
    ] {
        for forbidden in [
            "checkForUpdates()",
            "updates.download",
            "downloadTask",
            "download(for",
            "download(from",
            "Sparkle",
            "scheduledTimer",
            "NSBackgroundActivityScheduler",
            "emerald-core.com/api/version.json",
        ] {
            assert!(
                !source.contains(forbidden),
                "{path} retains self-update marker {forbidden:?}"
            );
        }
        let lines: Vec<&str> = source.lines().collect();
        for (index, line) in lines.iter().enumerate() {
            if line.contains("UpdateChecker.checkAndTell()") {
                let button =
                    line.contains("Button(") || index > 0 && lines[index - 1].contains("Button(");
                assert!(
                    button,
                    "{path}:{} checks for updates outside a button",
                    index + 1
                );
            }
        }
    }
    assert!(
        about.contains("https://api.github.com/repos/AbletonPilot/emerald-core/releases/latest"),
        "the check asks for GitHub's latest release"
    );
    assert!(
        fs::metadata("emerald-gui/EmeraldCore/Core/UpdateChecker.swift").is_err(),
        "the hand-written update feed source must stay absent"
    );
    assert!(
        verifier.contains("emerald-core.com/api/version.json"),
        "the final artifact gate must reject the old custom update feed"
    );
}

#[test]
fn generated_app_store_ffi_has_no_direct_distribution_methods() {
    let swift_path =
        "emerald-gui/Packages/EmeraldRustFFI/Sources/EmeraldRustFFI/emerald_core.swift";
    let swift = fs::read_to_string(swift_path)
        .unwrap_or_else(|error| panic!("failed to read {swift_path}: {error}"));
    let forbidden_swift_methods = [
        "checkPermissions",
        "openFdaSettings",
        "openAccessibilitySettings",
        "executePerformanceTask",
        "diagnoseSpeed",
        "startRealtimeProtection",
        "stopRealtimeProtection",
        "isRealtimeRunning",
        "getRealtimeStats",
        "getRealtimeEventPage",
        "clearRealtimeEvents",
        "realtimeDefaultConfig",
        "shredFiles",
        "prepareShredFiles",
        "executeShredFiles",
        "revokeShredFiles",
        "scanAppReset",
        "executeAppReset",
        "revokeAppReset",
        "scanUniversalBinaries",
        "thinUniversalBinaries",
        "scanSystemExtensions",
        "deactivateSystemExtension",
        "schedulerStatus",
        "schedulerEnable",
        "schedulerDisable",
        "startUpdateScheduler",
        "stopUpdateScheduler",
        "isUpdateSchedulerRunning",
        "triggerUpdateCheck",
        "getMachineId",
        "getLicenseInfo",
        "activateLicense",
        "activateLicenseWithKey",
        "deactivateLicense",
        "isLicensed",
        "validateLicenseOnline",
        "updateSingleApp",
        "updateSingleAppWithOptions",
        "updateAllApps",
        "updateAllAppsCancellable",
        "toggleStartupItem",
    ];

    for method in forbidden_swift_methods {
        let marker = format!("func {method}(");
        assert!(
            !swift.contains(&marker),
            "{swift_path} still exports direct-distribution method {method:?}"
        );
    }

    for forbidden_type in [
        "public struct FfiAppResetPreview",
        "public struct FfiBatchUpdateResult",
        "public struct FfiPerformanceResult",
        "public struct FfiRealtimeConfig",
        "public struct FfiScheduleStatus",
        "public struct FfiShredResult",
        "public struct FfiSystemExtension",
        "public struct FfiUniversalBinary",
    ] {
        assert!(
            !swift.contains(forbidden_type),
            "{swift_path} retains direct-distribution type {forbidden_type:?}"
        );
    }

    let header_paths = [
        "emerald-gui/Packages/EmeraldRustFFI/Sources/EmeraldRustFFI/emerald_coreFFI.h",
        "emerald-gui/Packages/EmeraldRustFFI/include/emerald_coreFFI.h",
    ];
    let forbidden_header_methods = [
        "check_permissions",
        "open_fda_settings",
        "open_accessibility_settings",
        "execute_performance_task",
        "diagnose_speed",
        "start_realtime_protection",
        "stop_realtime_protection",
        "is_realtime_running",
        "get_realtime_stats",
        "get_realtime_event_page",
        "clear_realtime_events",
        "realtime_default_config",
        "shred_files",
        "prepare_shred_files",
        "execute_shred_files",
        "revoke_shred_files",
        "scan_app_reset",
        "execute_app_reset",
        "revoke_app_reset",
        "scan_universal_binaries",
        "thin_universal_binaries",
        "scan_system_extensions",
        "deactivate_system_extension",
        "scheduler_status",
        "scheduler_enable",
        "scheduler_disable",
        "start_update_scheduler",
        "stop_update_scheduler",
        "is_update_scheduler_running",
        "trigger_update_check",
        "get_machine_id",
        "get_license_info",
        "activate_license",
        "activate_license_with_key",
        "deactivate_license",
        "is_licensed",
        "validate_license_online",
        "update_single_app",
        "update_single_app_with_options",
        "update_all_apps",
        "update_all_apps_cancellable",
        "toggle_startup_item",
    ];

    for path in header_paths {
        let generated = fs::read_to_string(path)
            .unwrap_or_else(|error| panic!("failed to read {path}: {error}"));
        for method in forbidden_header_methods {
            let marker = format!("fn_method_emeraldengine_{method}(");
            assert!(
                !generated.contains(&marker),
                "{path} still exports direct-distribution method {method:?}"
            );
        }
    }
}

#[test]
fn app_store_cloud_discovery_has_no_ambient_ffi_entry() {
    for path in [
        "bindings/swift/emerald_core.swift",
        "emerald-gui/Packages/EmeraldRustFFI/Sources/EmeraldRustFFI/emerald_core.swift",
    ] {
        assert!(!fs::read_to_string(path)
            .unwrap()
            .contains("func detectCloudProviders("));
    }
    assert!(!fs::read_to_string("bindings/swift/emerald_coreFFI.h")
        .unwrap()
        .contains("_emeraldengine_detect_cloud_providers"));
}

#[test]
fn legacy_cli_target_requires_direct_distribution() {
    let output = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--locked",
            "--offline",
            "--no-deps",
            "--format-version",
            "1",
        ])
        .output()
        .expect("Cargo metadata must be available without building or running the CLI");
    assert!(output.status.success());
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let package = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|package| package["name"] == "emerald-core")
        .unwrap();
    let targets = package["targets"].as_array().unwrap();
    let cli = targets
        .iter()
        .find(|target| target["name"] == "emerald-core")
        .unwrap();
    assert_eq!(
        cli["required-features"],
        serde_json::json!(["direct-distribution"])
    );
    let bindgen = targets
        .iter()
        .find(|target| target["name"] == "uniffi-bindgen")
        .unwrap();
    assert!(bindgen
        .get("required-features")
        .is_none_or(|features| features.as_array().unwrap().is_empty()));
}

#[test]
fn app_store_rust_build_is_feature_isolated_and_dead_stripped() {
    let cargo = fs::read_to_string("Cargo.toml").expect("Cargo.toml must be readable");
    assert!(
        cargo.contains("app-store = [\"yara-x/pulley\"]"),
        "App Store isolation must select interpreted YARA conditions"
    );

    let build_script = fs::read_to_string("emerald-gui/Scripts/build_rust.sh")
        .expect("Rust build script must be readable");
    for required in [
        "--app-store",
        "--no-default-features",
        "--features app-store",
    ] {
        assert!(
            build_script.contains(required),
            "App Store Rust build omits isolation marker {required:?}"
        );
    }

    let project =
        fs::read_to_string("emerald-gui/project.yml").expect("project.yml must be readable");
    assert!(
        project.contains("DEAD_CODE_STRIPPING: YES"),
        "Release must dead-strip unreachable static-library code"
    );
    assert!(
        project.contains("LD_EXPORT_SYMBOLS: NO"),
        "Release must not preserve every public Rust symbol as an executable export"
    );
}

#[test]
fn selected_root_registration_is_opaque_and_bridge_only() {
    let generated_path =
        "emerald-gui/Packages/EmeraldRustFFI/Sources/EmeraldRustFFI/emerald_core.swift";
    let generated = fs::read_to_string(generated_path)
        .unwrap_or_else(|error| panic!("failed to read {generated_path}: {error}"));
    for required in [
        "func registerSelectedRoot(scopedPath: String)",
        "func revokeSelectedRoot(authorityId: String)",
        "public struct FfiSelectedRootAuthority",
        "public var authorityId: String",
        "public var safeLabel: String",
    ] {
        assert!(
            generated.contains(required),
            "generated selected-root boundary is missing {required:?}"
        );
    }

    let bridge_path = "emerald-gui/EmeraldCore/Core/EmeraldBridge.swift";
    let bridge = fs::read_to_string(bridge_path)
        .unwrap_or_else(|error| panic!("failed to read {bridge_path}: {error}"));
    for required in [
        "func registerSelectedRoot(scopedURL: URL)",
        "engine.registerSelectedRoot(scopedPath: scopedPath)",
        "func revokeSelectedRoot(authorityID: String)",
        "engine.revokeSelectedRoot(authorityId: authorityID)",
    ] {
        assert!(
            bridge.contains(required),
            "trusted bridge is missing selected-root seam {required:?}"
        );
    }

    let coordinator_path = "emerald-gui/EmeraldCore/Core/FileAccess/ScopedAccessCoordinator.swift";
    let coordinator = fs::read_to_string(coordinator_path)
        .unwrap_or_else(|error| panic!("failed to read {coordinator_path}: {error}"));
    assert!(
        coordinator
            .contains("defer { registrar.revokeSelectedRoot(authorityID: authority.authorityID) }"),
        "selected-root authority must be revoked on every operation exit"
    );

    for entry in WalkDir::new("emerald-gui/EmeraldCore/Features") {
        let entry = entry.expect("App Store feature source must be readable");
        let path = entry.path();
        if !entry.file_type().is_file() || path.extension() != Some(OsStr::new("swift")) {
            continue;
        }
        let source = fs::read_to_string(path)
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
        for forbidden in [
            "registerSelectedRoot(",
            "revokeSelectedRoot(",
            "scopedPath:",
        ] {
            assert!(
                !source.contains(forbidden),
                "{} bypasses the trusted selected-root bridge with {forbidden:?}",
                path.display()
            );
        }
    }
}

#[test]
fn generated_storage_scans_accept_only_selected_root_authorities() {
    let generated_path =
        "emerald-gui/Packages/EmeraldRustFFI/Sources/EmeraldRustFFI/emerald_core.swift";
    let generated = fs::read_to_string(generated_path)
        .unwrap_or_else(|error| panic!("failed to read {generated_path}: {error}"));

    for forbidden in [
        "func analyzeDisk(path: String",
        "func scanLargeFiles(minSizeMb:",
        "func scanOldFiles(minAgeDays:",
        "func scanLargeOldFiles(minSizeMb:",
    ] {
        assert!(
            !generated.contains(forbidden),
            "App Store binding retains raw or implicit-home Storage API {forbidden:?}"
        );
    }
    for required in [
        "func analyzeSelectedRoot(authorityId: String",
        "func scanLargeFilesSelectedRoot(authorityId: String",
        "func scanOldFilesSelectedRoot(authorityId: String",
        "func scanLargeOldFilesSelectedRoot(authorityId: String",
        "func cleanupSelectedStorage(authorityId: String",
    ] {
        assert!(
            generated.contains(required),
            "App Store binding is missing authority-scoped Storage API {required:?}"
        );
    }

    for (record, next_record) in [
        (
            "public struct FfiDiskUsageEntry",
            "public struct FfiDownloadReviewItem",
        ),
        (
            "public struct FfiLargeFile",
            "public struct FfiLargeFileScanResult",
        ),
    ] {
        let start = generated.find(record).expect("required Storage record");
        let end = generated[start..]
            .find(next_record)
            .map(|offset| start + offset)
            .unwrap_or(generated.len());
        let declaration = &generated[start..end];
        for forbidden in ["var path:", "var root:", "var url:"] {
            assert!(
                !declaration.contains(forbidden),
                "{record} leaks filesystem authority through {forbidden:?}"
            );
        }
    }

    for source_path in [
        "emerald-gui/EmeraldCore/Features/Files/SpaceLensView.swift",
        "emerald-gui/EmeraldCore/Features/Files/SpaceLensViewModel.swift",
        "emerald-gui/EmeraldCore/Features/Files/SpaceLensComponents.swift",
        "emerald-gui/EmeraldCore/Features/Files/LargeOldFilesView.swift",
        "emerald-gui/EmeraldCore/Features/Files/LargeOldFilesViewModel.swift",
        "emerald-gui/EmeraldCore/Features/Files/LargeOldFileRow.swift",
    ] {
        let source = fs::read_to_string(source_path)
            .unwrap_or_else(|error| panic!("failed to read {source_path}: {error}"));
        for forbidden in [
            "NSHomeDirectory()",
            "entry.path",
            "file.path",
            "URL(fileURLWithPath:",
            "analyzeHomePath",
            "analyzeDisk(path:",
            "scanLargeFiles(minSizeMb:",
        ] {
            assert!(
                !source.contains(forbidden),
                "{source_path} retains raw/implicit Storage authority {forbidden:?}"
            );
        }
    }
}

#[test]
fn generated_downloads_api_is_selected_root_opaque_and_trash_only() {
    let generated_path =
        "emerald-gui/Packages/EmeraldRustFFI/Sources/EmeraldRustFFI/emerald_core.swift";
    let generated = fs::read_to_string(generated_path)
        .unwrap_or_else(|error| panic!("failed to read {generated_path}: {error}"));

    for forbidden in [
        "func scanDownloads(oldDays:",
        "public struct FfiDownloadItem",
        "public struct FfiDownloadsScanResult",
    ] {
        assert!(
            !generated.contains(forbidden),
            "App Store binding retains legacy Downloads API {forbidden:?}"
        );
    }
    for required in [
        "func scanDownloadsSelectedRoot(authorityId: String, oldDays: UInt64, callback: FfiProgressCallback, cancelToken: CancellationToken)",
        "func cleanupSelectedStorage(authorityId: String",
        "public struct FfiDownloadReviewItem",
        "public struct FfiSelectedDownloadsReview",
    ] {
        assert!(
            generated.contains(required),
            "App Store binding is missing Downloads authority contract {required:?}"
        );
    }

    let start = generated
        .find("public struct FfiDownloadReviewItem")
        .expect("selected Downloads review item");
    let end = generated[start..]
        .find("public struct FfiDuplicateCandidate")
        .map(|offset| start + offset)
        .expect("selected Downloads item record boundary");
    let declaration = &generated[start..end];
    for forbidden in ["var path:", "var root:", "var url:", "var reason:"] {
        assert!(
            !declaration.contains(forbidden),
            "Downloads review leaks authority through {forbidden:?}"
        );
    }

    let start = generated
        .find("public struct FfiSelectedDownloadsReview")
        .expect("selected Downloads review");
    let end = generated[start..]
        .find("public struct FfiSelectedRootAuthority")
        .map(|offset| start + offset)
        .expect("selected Downloads review record boundary");
    let declaration = &generated[start..end];
    for forbidden in ["var path:", "var root:", "var url:", "var reason:"] {
        assert!(
            !declaration.contains(forbidden),
            "Downloads review leaks authority through {forbidden:?}"
        );
    }

    for source_path in [
        "emerald-gui/EmeraldCore/Features/Files/DownloadsCleanupView.swift",
        "emerald-gui/EmeraldCore/Features/Files/DownloadsCleanupViewModel.swift",
        "emerald-gui/EmeraldCore/Core/FileAccess/SelectedDownloadsAccessService.swift",
    ] {
        let source = fs::read_to_string(source_path)
            .unwrap_or_else(|error| panic!("failed to read {source_path}: {error}"));
        for forbidden in [
            "scanDownloads(oldDays:",
            "item.path",
            "selectedPaths",
            "URL(fileURLWithPath:",
            "NSHomeDirectory()",
            "cleanup(filePaths:",
        ] {
            assert!(
                !source.contains(forbidden),
                "{source_path} retains raw/implicit Downloads authority {forbidden:?}"
            );
        }
    }
}

#[test]
fn broken_preferences_product_route_is_selected_root_read_only() {
    let generated = fs::read_to_string("bindings/swift/emerald_core.swift").unwrap();
    assert!(generated.contains("func scanBrokenPreferencesSelectedRoot("));
    assert!(generated.contains("func validateBrokenPreferencesReview("));
    assert!(!generated.contains("func scanBrokenPreferences()"));
    let view =
        fs::read_to_string("emerald-gui/EmeraldCore/Features/Cleanup/BrokenPreferencesView.swift")
            .unwrap();
    let vm = fs::read_to_string(
        "emerald-gui/EmeraldCore/Features/Cleanup/BrokenPreferencesViewModel.swift",
    )
    .unwrap();
    let service = fs::read_to_string(
        "emerald-gui/EmeraldCore/Core/FileAccess/SelectedPreferencesAccessService.swift",
    )
    .unwrap();
    assert!(service.contains("coordinator.withRegisteredAccess"));
    assert!(service.contains("engine.scanBrokenPreferencesSelectedRoot"));
    for forbidden in [
        "cleanBrokenPreferences(",
        "executeCleanup(",
        "removeItem(",
        "confirmationDialog(",
        "selectedPaths",
        "FileManager",
        "Toggle(",
    ] {
        assert!(
            !view.contains(forbidden),
            "Review must stay read-only: {forbidden}"
        );
        assert!(
            !vm.contains(forbidden),
            "VM must stay read-only: {forbidden}"
        );
    }
    let types = fs::read_to_string("src/ffi/types.rs").unwrap();
    let public = types
        .split("pub struct FfiPreferenceObservation {")
        .nth(1)
        .unwrap()
        .split('}')
        .next()
        .unwrap();
    assert!(!public.contains("path:"));
    let policy =
        fs::read_to_string("emerald-gui/EmeraldCore/Navigation/AppStoreReleasePolicy.swift")
            .unwrap();
    assert!(policy.contains("return appStoreReleaseState == .verified"));
    let scope: serde_json::Value =
        serde_json::from_str(&fs::read_to_string("verification/app_store_v1_scope.json").unwrap())
            .unwrap();
    assert_eq!(
        scope["features"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["id"] == "broken-preferences")
            .unwrap()["state"],
        "blocked"
    );
}

#[test]
fn screenshots_product_route_reuses_selected_file_authority_not_legacy_home_scan() {
    let generated = fs::read_to_string("bindings/swift/emerald_core.swift").unwrap();
    assert!(generated.contains("func scanScreenshotsSelectedRoot(authorityId: String, callback: FfiProgressCallback, cancelToken: CancellationToken)"));
    assert!(!generated.contains("func scanScreenshots()"));
    let route =
        fs::read_to_string("emerald-gui/EmeraldCore/Navigation/ProductAreaDetailView.swift")
            .unwrap();
    let screenshots_route = route
        .split("case .screenshots:")
        .nth(1)
        .unwrap()
        .split("case .brokenPreferences")
        .next()
        .unwrap();
    assert!(screenshots_route.contains("reviewScope: .screenshots"));
    assert!(!screenshots_route.contains("ScreenshotsView("));
    let service = fs::read_to_string(
        "emerald-gui/EmeraldCore/Core/FileAccess/SelectedDownloadsAccessService.swift",
    )
    .unwrap();
    assert!(service.contains("coordinator.withRegisteredAccess"));
    assert!(service.contains("engine.scanScreenshotsSelectedRoot"));
    assert!(service.contains(".screenshotsClean : .downloadsClean"));
    assert!(!service.contains("engine.scanScreenshots()"));
    assert!(!service.contains("FileManager.default"));
    let bridge = fs::read_to_string("emerald-gui/EmeraldCore/Core/EmeraldBridge.swift").unwrap();
    let legacy_adapter = bridge
        .split("func scanScreenshots() async")
        .nth(1)
        .unwrap()
        .split("\n    }")
        .next()
        .unwrap();
    assert!(legacy_adapter.contains("throw FileAccessError.unavailable"));
    assert!(!legacy_adapter.contains("engine.scanScreenshots()"));
}

#[test]
fn generated_duplicate_operations_accept_only_selected_root_authorities() {
    let generated_path =
        "emerald-gui/Packages/EmeraldRustFFI/Sources/EmeraldRustFFI/emerald_core.swift";
    let generated = fs::read_to_string(generated_path)
        .unwrap_or_else(|error| panic!("failed to read {generated_path}: {error}"));

    for required in [
        "func findDuplicatesSelectedRoot(authorityId: String",
        "func cleanupDuplicatesSelectedRoot(authorityId: String",
    ] {
        assert!(
            generated.contains(required),
            "App Store binding is missing selected-root Duplicates API {required:?}"
        );
    }

    for forbidden in [
        "public enum FfiDuplicateScanScope",
        "func findDuplicates(scope:",
        "func findDuplicatesControlled(scope:",
        "func cleanupDuplicates(candidateIds:",
    ] {
        assert!(
            !generated.contains(forbidden),
            "App Store binding retains implicit-home Duplicates API {forbidden:?}"
        );
    }
}

#[test]
fn generated_similar_image_operations_accept_only_selected_root_authorities() {
    let generated_path =
        "emerald-gui/Packages/EmeraldRustFFI/Sources/EmeraldRustFFI/emerald_core.swift";
    let generated = fs::read_to_string(generated_path)
        .unwrap_or_else(|error| panic!("failed to read {generated_path}: {error}"));

    for required in [
        "func scanSimilarImagesSelectedRoot(authorityId: String",
        "func cleanupSimilarImagesSelectedRoot(authorityId: String",
        "public var candidateId: String",
        "public var locationLabel: String",
        "public var isKeeper: Bool",
    ] {
        assert!(
            generated.contains(required),
            "App Store binding is missing selected-root Similar Images API {required:?}"
        );
    }

    for forbidden in [
        "func scanSimilarImages(paths:",
        "public var path: String\n    public var size: UInt64\n    public var width: UInt32",
    ] {
        assert!(
            !generated.contains(forbidden),
            "App Store binding retains raw-path Similar Images API {forbidden:?}"
        );
    }
}

#[test]
fn generated_malware_operations_accept_only_selected_root_authorities() {
    let generated_path =
        "emerald-gui/Packages/EmeraldRustFFI/Sources/EmeraldRustFFI/emerald_core.swift";
    let generated = fs::read_to_string(generated_path)
        .unwrap_or_else(|error| panic!("failed to read {generated_path}: {error}"));

    for required in [
        "func scanThreatsSelectedRoot(authorityId: String",
        "func handleThreatSelectedRoot(authorityId: String",
    ] {
        assert!(
            generated.contains(required),
            "App Store binding is missing selected-root Malware API {required:?}"
        );
    }

    for forbidden in [
        "func scanThreats(depth:",
        "func scanThreatsWithProgress(depth:",
        "func handleThreat(findingId:",
    ] {
        assert!(
            !generated.contains(forbidden),
            "App Store binding retains implicit-home or unscoped Malware API {forbidden:?}"
        );
    }

    let product_sources = [
        "emerald-gui/EmeraldCore/Features/Protection/MalwareRemovalView.swift",
        "emerald-gui/EmeraldCore/Features/Protection/MalwareRemovalViewModel.swift",
        "emerald-gui/EmeraldCore/Features/Protection/ThreatRow.swift",
    ];
    for path in product_sources {
        let source = fs::read_to_string(path)
            .unwrap_or_else(|error| panic!("failed to read {path}: {error}"));
        for forbidden in [
            "malware.action.deletePermanently",
            "malware.confirm.delete",
            "requestQuarantinedItemDelete",
            "confirmQuarantinedItemDelete",
        ] {
            assert!(
                !source.contains(forbidden),
                "App Store Malware UI retains permanent-removal surface {forbidden:?} in {path}"
            );
        }
    }

    for entry in WalkDir::new("emerald-gui/EmeraldCore/Resources") {
        let entry = entry.expect("App Store localization tree must be readable");
        if entry.file_name() != OsStr::new("Localizable.strings") {
            continue;
        }
        let source = fs::read_to_string(entry.path())
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", entry.path().display()));
        assert!(
            !source.contains("malware.action.deletePermanently")
                && !source.contains("malware.confirm.delete"),
            "App Store localization retains a Malware permanent-delete claim in {}",
            entry.path().display()
        );
    }
}

#[test]
fn app_store_ui_test_fixtures_are_compile_gated_by_debug() {
    let root = "emerald-gui/EmeraldCore";

    for entry in WalkDir::new(root) {
        let entry = entry.expect("App Store Swift source tree must be readable");
        let path = entry.path();
        if !entry.file_type().is_file() || path.extension() != Some(OsStr::new("swift")) {
            continue;
        }

        let source = fs::read_to_string(path)
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
        let mut conditional_debug_branches = Vec::new();

        for (index, line) in source.lines().enumerate() {
            let trimmed = line.trim();
            if let Some(condition) = trimmed.strip_prefix("#if ") {
                conditional_debug_branches.push(condition.split_whitespace().any(|v| v == "DEBUG"));
                continue;
            }
            if let Some(condition) = trimmed.strip_prefix("#elseif ") {
                let Some(branch) = conditional_debug_branches.last_mut() else {
                    panic!("{}:{} has #elseif without #if", path.display(), index + 1);
                };
                *branch = condition.split_whitespace().any(|v| v == "DEBUG");
                continue;
            }
            if trimmed == "#else" {
                let Some(branch) = conditional_debug_branches.last_mut() else {
                    panic!("{}:{} has #else without #if", path.display(), index + 1);
                };
                *branch = false;
                continue;
            }
            if trimmed == "#endif" {
                assert!(
                    conditional_debug_branches.pop().is_some(),
                    "{}:{} has #endif without #if",
                    path.display(),
                    index + 1
                );
                continue;
            }

            if line.contains("UITestFixture") {
                assert!(
                    conditional_debug_branches.iter().any(|branch| *branch),
                    "{}:{} exposes UI test fixture code outside #if DEBUG",
                    path.display(),
                    index + 1
                );
            }
        }

        assert!(
            conditional_debug_branches.is_empty(),
            "{} has an unterminated Swift conditional compilation block",
            path.display()
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn app_store_archive_verifier_rejects_forbidden_fixture_mutations() {
    let status = Command::new("/bin/sh")
        .arg("emerald-gui/Scripts/test_verify_app_store_archive.sh")
        .status()
        .expect("archive verifier fixture test must start");
    assert!(status.success(), "archive verifier fixture contract failed");
}

#[test]
fn app_store_archive_verifier_denies_privileged_updater_and_license_markers() {
    let verifier = fs::read_to_string("emerald-gui/Scripts/verify_app_store_archive.sh")
        .expect("App Store archive verifier must be readable");

    for marker in [
        "/usr/sbin/purge",
        "/usr/bin/dscacheutil",
        "/usr/bin/killall",
        "mDNSResponder",
        "SMJobBless",
        "com.emeraldcore.performance-helper",
        "executePerformanceTask",
        "updateSingleApp",
        "activateLicense",
        "validateLicenseOnline",
        "license.emeraldcore.app",
    ] {
        assert!(
            verifier.contains(marker),
            "App Store artifact verifier omits forbidden executable marker {marker:?}"
        );
    }
}

#[test]
fn local_release_profile_cannot_enable_debug_or_pass_the_default_shipping_gate() {
    let policy =
        fs::read_to_string("emerald-gui/EmeraldCore/Navigation/AppStoreReleasePolicy.swift")
            .unwrap();
    assert!(policy.contains("#elseif EMERALD_LOCAL_RELEASE_CANDIDATE"));
    assert!(policy.contains("#if DEBUG && EMERALD_LOCAL_RELEASE_CANDIDATE"));
    assert!(policy.contains("return appStoreReleaseState == .verified"));
    let verifier = fs::read_to_string("emerald-gui/Scripts/verify_app_store_archive.sh").unwrap();
    assert!(verifier.contains("local-candidate-not-shipping"));
    assert!(verifier.contains("local-candidate-signature"));
    let scheme = fs::read_to_string(
        "emerald-gui/EmeraldCore.xcodeproj/xcshareddata/xcschemes/EmeraldCoreLocalRelease.xcscheme",
    )
    .unwrap();
    assert!(scheme.contains("buildConfiguration = \"LocalRelease\""));
    assert!(scheme.contains("buildForArchiving = \"NO\""));
    let archive = scheme.split("<ArchiveAction").nth(1).unwrap();
    assert!(archive.contains("buildConfiguration = \"Release\""));
    assert!(!scheme.contains("-uiTest"));
}

#[test]
fn app_store_yara_uses_interpreted_conditions_without_runtime_exceptions() {
    let cargo = fs::read_to_string("Cargo.toml").unwrap();
    assert!(
        cargo.contains("app-store = [\"yara-x/pulley\"]"),
        "App Store YARA conditions must not execute unsigned JIT pages"
    );
    let entitlements =
        fs::read_to_string("emerald-gui/EmeraldCore/Resources/EmeraldCore.entitlements").unwrap();
    for exception in [
        "allow-jit",
        "allow-unsigned-executable-memory",
        "disable-library-validation",
    ] {
        assert!(
            !entitlements.contains(exception),
            "Do not hide a scanner bug with {exception}"
        );
    }
}
