#[cfg(test)]
mod protection_audit_tests {
    use emerald_core::models::protection::{ThreatCategory, ThreatInfo, ThreatSeverity};
    use emerald_core::protection::quarantine::{quarantine_threat_with_action, QuarantineAction};
    use std::fs;
    use tempfile::TempDir;

    // Raw threat metadata is not an execution authority. Permanent deletion
    // must consume a scan-bound prepared capability instead.
    #[test]
    fn raw_quarantine_delete_is_rejected_without_mutation() {
        let temp_dir = TempDir::new().unwrap();
        let test_path = temp_dir.path().join("test_threat.bin");
        fs::write(&test_path, b"malicious").unwrap();

        let threat = ThreatInfo {
            path: test_path.clone(),
            threat_name: "TEST.Threat".to_string(),
            severity: ThreatSeverity::High,
            category: ThreatCategory::Malware,
            description: "Test threat".to_string(),
            matched_rule: "test_rule".to_string(),
        };

        let result = quarantine_threat_with_action(&threat, QuarantineAction::Delete);
        assert!(!result.success);
        assert!(test_path.exists(), "unconfirmed threat must survive");
        assert!(result
            .error_message
            .as_deref()
            .is_some_and(|message| message.contains("prepared capability")));
    }
}
