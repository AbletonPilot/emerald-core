pub mod disk;
pub mod dns;
pub mod launch_services;
pub mod mail;
pub mod maintenance;
pub mod ram;
pub mod spotlight;
pub mod tmutil;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrivilegedFailure {
    Cancelled,
    PermissionDenied,
    Failed,
}

pub fn classify_privileged_failure(stderr: &[u8]) -> PrivilegedFailure {
    match exact_apple_script_error_code(stderr) {
        Some(-128) => PrivilegedFailure::Cancelled,
        Some(-60005) => PrivilegedFailure::PermissionDenied,
        _ => PrivilegedFailure::Failed,
    }
}

fn exact_apple_script_error_code(stderr: &[u8]) -> Option<i32> {
    let detail = std::str::from_utf8(stderr).ok()?.trim_end();
    let code = detail.strip_suffix(')')?.rsplit_once('(')?.1;
    code.parse().ok()
}

impl From<PrivilegedFailure> for crate::speed::performance_helper::StepTerminal {
    fn from(value: PrivilegedFailure) -> Self {
        match value {
            PrivilegedFailure::Cancelled => Self::Cancelled,
            PrivilegedFailure::PermissionDenied => Self::PermissionDenied,
            PrivilegedFailure::Failed => Self::Failed,
        }
    }
}

#[cfg(test)]
mod classification_tests {
    use super::*;

    #[test]
    fn user_cancel_is_not_permission_denial() {
        assert_eq!(
            classify_privileged_failure(b"execution error: User canceled. (-128)"),
            PrivilegedFailure::Cancelled
        );
    }

    #[test]
    fn denial_requires_a_specific_denial_signature() {
        assert_eq!(
            classify_privileged_failure(
                b"execution error: Not authorized to send Apple events. (-60005)"
            ),
            PrivilegedFailure::PermissionDenied
        );
        assert_eq!(
            classify_privileged_failure(b"Not authorized to send Apple events"),
            PrivilegedFailure::Failed,
            "free-form diagnostics are not trusted authorization facts"
        );
        assert_eq!(
            classify_privileged_failure(b"authorization database unavailable"),
            PrivilegedFailure::Failed,
            "the word authorization alone must not classify an unrelated failure"
        );
    }

    #[test]
    fn unrelated_not_permitted_text_is_not_a_trusted_denial() {
        assert_eq!(
            classify_privileged_failure(
                b"cleanup failed: backup destination not permitted by retention policy"
            ),
            PrivilegedFailure::Failed,
            "free-form child stderr is not a trusted authorization result"
        );
    }
}
