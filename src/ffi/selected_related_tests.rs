#![cfg(test)]

use super::*;

fn app(path: PathBuf, name: &str, bundle_id: &str) -> crate::uninstaller::InstalledApp {
    crate::uninstaller::InstalledApp {
        name: name.into(),
        bundle_id: bundle_id.into(),
        path,
        version: Some("1".into()),
        size: 1,
        is_app_store: false,
    }
}

#[test]
fn selected_related_uses_exact_app_and_root_authorities() {
    let fixture = tempfile::tempdir().unwrap();
    let first_path = fixture.path().join("First.app");
    let second_path = fixture.path().join("Second.app");
    std::fs::create_dir(&first_path).unwrap();
    std::fs::create_dir(&second_path).unwrap();
    let selected = fixture.path().join("selected");
    std::fs::create_dir_all(selected.join("Library/Caches")).unwrap();
    std::fs::write(selected.join("Library/Caches/com.example.same"), b"cache").unwrap();
    let engine = EmeraldEngine::new();
    let inventory = engine
        .publicize_installed_apps(vec![
            app(first_path, "Same", "com.example.same"),
            app(second_path, "Same", "com.example.same"),
        ])
        .unwrap();
    let grant = engine
        .register_selected_root(selected.canonicalize().unwrap().display().to_string())
        .unwrap();
    let result = engine
        .scan_application_related_selected_root(
            inventory[1].inventory_id.clone(),
            grant.authority_id.clone(),
            &CancellationToken::new(),
        )
        .unwrap();
    assert_eq!(result.status, FfiApplicationRelatedStatus::Completed);
    assert_eq!(result.files.len(), 1);
    assert_eq!(
        result.files[0].classification,
        FfiApplicationRelatedClassification::Ambiguous
    );
    assert_eq!(
        result.files[0].evidence_strength,
        FfiApplicationRelatedEvidenceStrength::Weak
    );
    assert_eq!(result.files[0].app_inventory_id, inventory[1].inventory_id);
    assert_eq!(result.files[0].source_authority_id, grant.authority_id);
    assert!(!result.files[0].candidate_id.contains("Caches"));
    assert!(!format!("{result:?}").contains(selected.to_string_lossy().as_ref()));

    let bad = engine.scan_application_related_selected_root(
        "missing".into(),
        grant.authority_id,
        &CancellationToken::new(),
    );
    assert!(bad.is_err());
}

#[test]
fn selected_related_rejects_revoked_authority_without_falling_back_to_new_root() {
    let fixture = tempfile::tempdir().unwrap();
    let bundle = fixture.path().join("Example.app");
    std::fs::create_dir(&bundle).unwrap();
    let first = fixture.path().join("first");
    let second = fixture.path().join("second");
    for root in [&first, &second] {
        std::fs::create_dir_all(root.join("Library/Caches")).unwrap();
        std::fs::write(root.join("Library/Caches/com.example.editor"), b"cache").unwrap();
    }
    let engine = EmeraldEngine::new();
    let inventory_id = engine
        .publicize_installed_apps(vec![app(bundle, "Example", "com.example.editor")])
        .unwrap()[0]
        .inventory_id
        .clone();
    let old = engine
        .register_selected_root(first.canonicalize().unwrap().display().to_string())
        .unwrap();
    let token = CancellationToken::new();
    let initial = engine
        .scan_application_related_selected_root(
            inventory_id.clone(),
            old.authority_id.clone(),
            &token,
        )
        .unwrap();
    assert_eq!(initial.status, FfiApplicationRelatedStatus::Completed);
    assert_eq!(initial.files.len(), 1);

    assert!(engine.revoke_selected_root(old.authority_id.clone()));
    let current = engine
        .register_selected_root(second.canonicalize().unwrap().display().to_string())
        .unwrap();
    assert_ne!(old.authority_id, current.authority_id);
    assert!(matches!(
        engine.scan_application_related_selected_root(
            inventory_id.clone(),
            old.authority_id,
            &token,
        ),
        Err(EmeraldError::PermissionDenied { .. })
    ));
    let current_result = engine
        .scan_application_related_selected_root(inventory_id, current.authority_id.clone(), &token)
        .unwrap();
    assert_eq!(current_result.source_authority_id, current.authority_id);
    assert_eq!(current_result.files.len(), 1);
}

#[test]
fn selected_related_preserves_partial_and_cancelled_truth() {
    let fixture = tempfile::tempdir().unwrap();
    let bundle = fixture.path().join("Example.app");
    std::fs::create_dir(&bundle).unwrap();
    let selected = fixture.path().join("selected");
    std::fs::create_dir_all(selected.join("Library/Caches")).unwrap();
    std::fs::write(selected.join("Library/Caches/com.example.editor"), b"cache").unwrap();
    std::fs::write(selected.join("Library/Preferences"), b"not a directory").unwrap();
    let engine = EmeraldEngine::new();
    let inventory = engine
        .publicize_installed_apps(vec![app(bundle, "Example", "com.example.editor")])
        .unwrap();
    let grant = engine
        .register_selected_root(selected.canonicalize().unwrap().display().to_string())
        .unwrap();
    let result = engine
        .scan_application_related_selected_root(
            inventory[0].inventory_id.clone(),
            grant.authority_id.clone(),
            &CancellationToken::new(),
        )
        .unwrap();
    assert_eq!(result.status, FfiApplicationRelatedStatus::Partial);
    assert_eq!(result.files.len(), 1);
    assert!(!result.issues.is_empty());

    let token = CancellationToken::new();
    token.cancel();
    let cancelled = engine
        .scan_application_related_selected_root(
            inventory[0].inventory_id.clone(),
            grant.authority_id,
            &token,
        )
        .unwrap();
    assert_eq!(cancelled.status, FfiApplicationRelatedStatus::Cancelled);
}

#[test]
fn selected_related_rejects_replaced_root_and_app() {
    let fixture = tempfile::tempdir().unwrap();
    let bundle = fixture.path().join("Example.app");
    std::fs::create_dir(&bundle).unwrap();
    let selected = fixture.path().join("selected");
    std::fs::create_dir(&selected).unwrap();
    let engine = EmeraldEngine::new();
    let inventory = engine
        .publicize_installed_apps(vec![app(bundle.clone(), "Example", "com.example.editor")])
        .unwrap();
    let grant = engine
        .register_selected_root(selected.canonicalize().unwrap().display().to_string())
        .unwrap();
    std::fs::rename(&selected, fixture.path().join("old-root")).unwrap();
    std::fs::create_dir(&selected).unwrap();
    assert!(matches!(
        engine.scan_application_related_selected_root(
            inventory[0].inventory_id.clone(),
            grant.authority_id,
            &CancellationToken::new()
        ),
        Err(EmeraldError::IdentityChanged { .. })
    ));

    let new_grant = engine
        .register_selected_root(selected.canonicalize().unwrap().display().to_string())
        .unwrap();
    std::fs::rename(&bundle, fixture.path().join("old-app")).unwrap();
    std::fs::create_dir(&bundle).unwrap();
    assert!(matches!(
        engine.scan_application_related_selected_root(
            inventory[0].inventory_id.clone(),
            new_grant.authority_id,
            &CancellationToken::new()
        ),
        Err(EmeraldError::IdentityChanged { .. })
    ));
}

#[test]
fn selected_related_expired_inventory_requires_refresh_but_keeps_root_authority() {
    let fixture = tempfile::tempdir().unwrap();
    let bundle = fixture.path().join("Example.app");
    std::fs::create_dir(&bundle).unwrap();
    let selected = fixture.path().join("selected");
    std::fs::create_dir_all(selected.join("Library/Caches")).unwrap();
    std::fs::write(selected.join("Library/Caches/com.example.editor"), b"cache").unwrap();
    let engine = EmeraldEngine::new();
    let app = app(bundle, "Example", "com.example.editor");
    let old_id = engine.publicize_installed_apps(vec![app.clone()]).unwrap()[0]
        .inventory_id
        .clone();
    let grant = engine
        .register_selected_root(selected.canonicalize().unwrap().display().to_string())
        .unwrap();
    engine
        .installed_app_inventory
        .lock()
        .unwrap()
        .get_mut(&old_id)
        .unwrap()
        .captured_at =
        Instant::now() - EmeraldEngine::INSTALLED_APP_INVENTORY_TTL - Duration::from_secs(1);

    assert!(matches!(
        engine.scan_application_related_selected_root(
            old_id.clone(),
            grant.authority_id.clone(),
            &CancellationToken::new()
        ),
        Err(EmeraldError::InputUnavailable { .. })
    ));

    let new_id = engine.publicize_installed_apps(vec![app]).unwrap()[0]
        .inventory_id
        .clone();
    assert_ne!(new_id, old_id);
    assert!(matches!(
        engine.scan_application_related_selected_root(
            old_id,
            grant.authority_id.clone(),
            &CancellationToken::new()
        ),
        Err(EmeraldError::InputUnavailable { .. })
    ));
    let result = engine
        .scan_application_related_selected_root(
            new_id.clone(),
            grant.authority_id,
            &CancellationToken::new(),
        )
        .unwrap();
    assert_eq!(result.app_inventory_id, new_id);
    assert_eq!(result.files.len(), 1);
}
