#[cfg(test)]
mod ffi_cleanup_safety {
    use emerald_core::ffi::{EmeraldError, FfiFeature};
    use tempfile::TempDir;

    #[test]
    fn raw_path_cleanup_without_feature_preview_is_rejected() {
        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.txt");
        std::fs::write(&test_file, b"test content").unwrap();

        let file_paths = vec![test_file.to_string_lossy().to_string()];

        let opts = emerald_core::ffi::FfiCleanupOptions {
            use_trash: false,
            secure_delete: false,
            force: false,
            dry_run: true,
        };

        let engine = emerald_core::ffi::EmeraldEngine::new();
        let result = engine.cleanup(file_paths, opts, FfiFeature::SystemJunkClean);

        assert!(matches!(
            result,
            Err(EmeraldError::PermissionDenied { ref msg })
                if msg.contains("fresh scanner preview")
        ));
        assert!(
            test_file.exists(),
            "raw paths without a feature preview must never be deleted"
        );
    }
}
