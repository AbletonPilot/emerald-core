#![cfg(test)]

use super::*;
use std::sync::Arc;

#[test]
fn owner_persistence_ffi_restore_cannot_become_a_live_inventory_or_review_id() {
    use crate::ffi::types::{FfiApplicationOwnerHistoryState, FfiApplicationOwnerPresence};
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("Applications");
    let path = root.join("Same.app");
    std::fs::create_dir_all(path.join("Contents")).unwrap();
    let mut plist = plist::Dictionary::new();
    plist.insert(
        "CFBundleIdentifier".into(),
        plist::Value::String("com.example.duplicate".into()),
    );
    plist::Value::Dictionary(plist)
        .to_file_xml(path.join("Contents/Info.plist"))
        .unwrap();
    let scanner = Uninstaller::with_paths(root.clone(), base.join("home"));
    let store_path = base.join("owners.json");
    let engine = EmeraldEngine::new();
    *engine.application_owner_history.lock().unwrap() =
        crate::uninstaller::OwnerHistory::with_store(store_path.clone(), vec![root.clone()]);
    let first = engine
        .publicize_application_inventory(scanner.inventory_report())
        .unwrap();
    assert_eq!(
        first.owner_history_state,
        FfiApplicationOwnerHistoryState::Saved
    );
    let owner_id = first.owners[0].owner_id.clone();
    std::fs::rename(path, base.join("Moved.app")).unwrap();
    let restored = EmeraldEngine::new();
    *restored.application_owner_history.lock().unwrap() =
        crate::uninstaller::OwnerHistory::with_store(store_path, vec![root]);
    let report = restored
        .publicize_application_inventory(scanner.inventory_report())
        .unwrap();
    assert_eq!(report.owners[0].owner_id, owner_id);
    assert_eq!(
        report.owners[0].presence,
        FfiApplicationOwnerPresence::RestoredUnverified
    );
    assert_eq!(
        report.owner_history_state,
        FfiApplicationOwnerHistoryState::Saved
    );
    assert!(report.apps.is_empty());
    assert!(restored.installed_app_inventory_target(&owner_id).is_err());
    assert!(restored
        .installed_app_inventory_target(&first.apps[0].inventory_id)
        .is_err());
    assert!(restored.selected_related_reviews.lock().unwrap().is_empty());
    assert!(restored
        .selected_related_confirmations
        .lock()
        .unwrap()
        .is_empty());
}

#[test]
fn owner_evidence_ffi_retains_observations_but_never_revives_live_or_cleanup_authority() {
    use crate::ffi::types::FfiApplicationOwnerPresence;
    use crate::uninstaller::{InventoryReport, InventoryRoot, InventoryRootState};
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap().join("Same.app");
    std::fs::create_dir_all(path.join("Contents")).unwrap();
    let mut plist = plist::Dictionary::new();
    plist.insert(
        "CFBundleIdentifier".into(),
        plist::Value::String("com.example.duplicate".into()),
    );
    plist::Value::Dictionary(plist)
        .to_file_xml(path.join("Contents/Info.plist"))
        .unwrap();
    let report = |apps| InventoryReport {
        apps,
        roots: vec![
            (InventoryRoot::Applications, InventoryRootState::Enumerated),
            (InventoryRoot::UserApplications, InventoryRootState::Missing),
        ],
    };
    let engine = EmeraldEngine::new();
    let first = engine
        .publicize_application_inventory(report(vec![app(path.clone())]))
        .unwrap();
    let owner_id = first.owners[0].owner_id.clone();
    assert_ne!(owner_id, first.apps[0].inventory_id);
    assert_eq!(
        first.owners[0].presence,
        FfiApplicationOwnerPresence::Present
    );
    assert!(engine.installed_app_inventory_target(&owner_id).is_err());
    std::fs::rename(&path, temp.path().join("OutsideInventory.app")).unwrap();
    let later = engine
        .publicize_application_inventory(report(vec![]))
        .unwrap();
    assert!(later.apps.is_empty());
    assert_eq!(later.owners[0].owner_id, owner_id);
    assert_eq!(
        later.owners[0].presence,
        FfiApplicationOwnerPresence::NotFoundInKnownRoots
    );
    assert!(engine
        .installed_app_inventory_target(&first.apps[0].inventory_id)
        .is_err());
    assert!(engine.installed_app_inventory_target(&owner_id).is_err());
    assert!(engine.selected_related_reviews.lock().unwrap().is_empty());
    assert!(EmeraldEngine::new()
        .publicize_application_inventory(report(vec![]))
        .unwrap()
        .owners
        .is_empty());
}

#[test]
fn inventory_coverage_ffi_keeps_partial_rows_opaque_and_failure_revokes_old_ids() {
    use crate::uninstaller::{InventoryReport, InventoryRoot, InventoryRootState};
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("Same.app");
    std::fs::create_dir(&path).unwrap();
    let engine = EmeraldEngine::new();
    let report = engine
        .publicize_application_inventory(InventoryReport {
            apps: vec![app(path)],
            roots: vec![
                (InventoryRoot::Applications, InventoryRootState::Enumerated),
                (
                    InventoryRoot::UserApplications,
                    InventoryRootState::PermissionRequired,
                ),
            ],
        })
        .unwrap();
    assert_eq!(report.status, FfiApplicationInventoryStatus::Partial);
    assert_eq!(report.apps.len(), 1);
    assert!(!report.apps[0].path.starts_with('/'));
    assert_eq!(
        report.coverage[1].state,
        FfiApplicationInventoryRootState::PermissionRequired
    );
    let failed = engine
        .publicize_application_inventory(InventoryReport {
            apps: vec![],
            roots: vec![
                (
                    InventoryRoot::Applications,
                    InventoryRootState::Inaccessible,
                ),
                (
                    InventoryRoot::UserApplications,
                    InventoryRootState::PermissionRequired,
                ),
            ],
        })
        .unwrap();
    assert_eq!(failed.status, FfiApplicationInventoryStatus::Failed);
    assert!(engine
        .installed_app_inventory_target(&report.apps[0].inventory_id)
        .is_err());
}

#[derive(Clone, Default)]
struct RecordingIconCallback(Arc<Mutex<Vec<String>>>);

impl FfiInstalledAppIconCallback for RecordingIconCallback {
    fn load_icon(&self, validated_path: String) -> Vec<u8> {
        self.0.lock().unwrap().push(validated_path);
        vec![1, 2, 3]
    }
}

fn app(path: PathBuf) -> crate::uninstaller::InstalledApp {
    crate::uninstaller::InstalledApp {
        name: "Duplicate".into(),
        bundle_id: "com.example.duplicate".into(),
        path,
        version: Some("1.0".into()),
        size: 1,
        is_app_store: false,
    }
}

#[test]
fn installed_app_icon_uses_exact_inventory_identity_not_name_or_bundle_id() {
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("First/Duplicate.app");
    let second = temp.path().join("Second/Duplicate.app");
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    let engine = EmeraldEngine::new();
    let public = engine
        .publicize_installed_apps(vec![
            app(first.canonicalize().unwrap()),
            app(second.canonicalize().unwrap()),
        ])
        .unwrap();
    let callback = RecordingIconCallback::default();

    assert_eq!(public[0].name, public[1].name);
    assert_eq!(public[0].bundle_id, public[1].bundle_id);
    assert_ne!(public[0].inventory_id, public[1].inventory_id);
    assert!(!public[0].path.starts_with('/'));
    assert_eq!(
        engine
            .load_installed_app_icon(public[1].inventory_id.clone(), Box::new(callback.clone()))
            .unwrap(),
        vec![1, 2, 3]
    );
    assert_eq!(
        callback.0.lock().unwrap().as_slice(),
        &[second.canonicalize().unwrap().display().to_string()]
    );
}

#[test]
fn installed_app_inventory_keeps_unchanged_ids_across_independent_scans() {
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("First/Duplicate.app");
    let second = temp.path().join("Second/Duplicate.app");
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    let engine = EmeraldEngine::new();
    let scan = || vec![app(first.clone()), app(second.clone())];
    let initial = engine.publicize_installed_apps(scan()).unwrap();
    let later = engine.publicize_installed_apps(scan()).unwrap();
    let callback = RecordingIconCallback::default();

    assert_eq!(initial[0].inventory_id, later[0].inventory_id);
    assert_eq!(initial[1].inventory_id, later[1].inventory_id);
    assert_ne!(initial[0].inventory_id, initial[1].inventory_id);
    assert!(engine
        .load_installed_app_icon(initial[0].inventory_id.clone(), Box::new(callback.clone()))
        .is_ok());
    assert_eq!(
        callback.0.lock().unwrap().as_slice(),
        &[first.canonicalize().unwrap().display().to_string()]
    );

    std::fs::rename(&first, temp.path().join("First/Moved.app")).unwrap();
    std::fs::create_dir(&first).unwrap();
    let replacement = engine.publicize_installed_apps(scan()).unwrap();
    assert_ne!(initial[0].inventory_id, replacement[0].inventory_id);
    assert_eq!(initial[1].inventory_id, replacement[1].inventory_id);
    assert!(engine
        .load_installed_app_icon(initial[0].inventory_id.clone(), Box::new(callback))
        .is_err());
}

#[test]
fn installed_app_icon_rejects_unknown_replaced_and_stale_identity_before_callback() {
    let temp = tempfile::tempdir().unwrap();
    let app_path = temp.path().join("Duplicate.app");
    std::fs::create_dir(&app_path).unwrap();
    let engine = EmeraldEngine::new();
    let public = engine
        .publicize_installed_apps(vec![app(app_path.clone())])
        .unwrap();
    let callback = RecordingIconCallback::default();

    assert!(engine
        .load_installed_app_icon("00".repeat(24), Box::new(callback.clone()))
        .is_err());
    std::fs::rename(&app_path, temp.path().join("Moved.app")).unwrap();
    std::fs::create_dir(&app_path).unwrap();
    assert!(matches!(
        engine.load_installed_app_icon(public[0].inventory_id.clone(), Box::new(callback.clone())),
        Err(EmeraldError::IdentityChanged { .. })
    ));
    engine.publicize_installed_apps(vec![]).unwrap();
    assert!(engine
        .load_installed_app_icon(public[0].inventory_id.clone(), Box::new(callback.clone()))
        .is_err());
    assert!(callback.0.lock().unwrap().is_empty());
}

struct ReplacingIconCallback;

impl FfiInstalledAppIconCallback for ReplacingIconCallback {
    fn load_icon(&self, validated_path: String) -> Vec<u8> {
        let path = PathBuf::from(validated_path);
        let moved = path.with_extension("moved");
        std::fs::rename(&path, moved).unwrap();
        std::fs::create_dir(&path).unwrap();
        vec![1, 2, 3]
    }
}

#[test]
fn installed_app_icon_discards_bytes_if_bundle_changes_during_native_callback() {
    let temp = tempfile::tempdir().unwrap();
    let app_path = temp.path().join("Current.app");
    std::fs::create_dir(&app_path).unwrap();
    let engine = EmeraldEngine::new();
    let public = engine
        .publicize_installed_apps(vec![app(app_path)])
        .unwrap();

    assert!(matches!(
        engine.load_installed_app_icon(
            public[0].inventory_id.clone(),
            Box::new(ReplacingIconCallback)
        ),
        Err(EmeraldError::IdentityChanged { .. })
    ));
}
