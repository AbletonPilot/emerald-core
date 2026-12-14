use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CleanupFeature {
    EmptyTrash,
    FreeMemory,
    BrokenPreferences,
    SystemJunk,
    MailAttachments,
    Duplicates,
    SimilarImages,
    Downloads,
    LargeOldFiles,
    SpaceLens,
    DevJunk,
    PhotoJunk,
    MusicJunk,
    Screenshots,
    Installers,
    IosBackups,
    UniversalBinaries,
    BrowserPrivacy,
    PrivacyTraces,
    Malware,
    RealtimeProtection,
    SpeedAction,
    StartupItem,
    SystemExtension,
    Extension,
    UninstallLeftovers,
    AppReset,
    Updater,
    CloudEvict,
    Shredder,
    AiWorkspace,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeletionMode {
    #[default]
    PermanentDelete,
    Trash,
    SecureDelete,
    Quarantine,
    PlatformManaged,
    Transform,
}

impl DeletionMode {
    /// Exact user-facing action represented by this mode.
    pub const fn action_label(self) -> &'static str {
        match self {
            Self::PermanentDelete => "Delete permanently",
            Self::Trash => "Move to Trash",
            Self::SecureDelete => "Secure delete",
            Self::Quarantine => "Quarantine",
            Self::PlatformManaged => "Use platform-managed cleanup",
            Self::Transform => "Transform",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeletionPolicy {
    pub default_mode: DeletionMode,
    pub allowed_modes: &'static [DeletionMode],
    pub requires_explicit_selection: bool,
    pub requires_destructive_confirmation: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CleanupModeError {
    #[error("trash and secure deletion cannot be requested together")]
    ConflictingModes,

    #[error("mode is unsupported by generic filesystem cleanup")]
    UnsupportedGenericMode,
}

const PERMANENT_ONLY: &[DeletionMode] = &[DeletionMode::PermanentDelete];
const TRASH_ONLY: &[DeletionMode] = &[DeletionMode::Trash];
const PERMANENT_OR_TRASH: &[DeletionMode] = &[DeletionMode::PermanentDelete, DeletionMode::Trash];
const PERMANENT_OR_SECURE: &[DeletionMode] =
    &[DeletionMode::PermanentDelete, DeletionMode::SecureDelete];
const QUARANTINE_ONLY: &[DeletionMode] = &[DeletionMode::Quarantine];
const PLATFORM_MANAGED_ONLY: &[DeletionMode] = &[DeletionMode::PlatformManaged];
const TRANSFORM_ONLY: &[DeletionMode] = &[DeletionMode::Transform];

const fn policy(
    default_mode: DeletionMode,
    allowed_modes: &'static [DeletionMode],
    requires_explicit_selection: bool,
) -> DeletionPolicy {
    DeletionPolicy {
        default_mode,
        allowed_modes,
        requires_explicit_selection,
        requires_destructive_confirmation: true,
    }
}

pub fn deletion_policy(feature: CleanupFeature) -> DeletionPolicy {
    match feature {
        // User decision 2026-11-19: caches and logs come back, so they are deleted at once;
        // the ones marked "Check first" go to the Trash.
        CleanupFeature::SystemJunk => {
            policy(DeletionMode::PermanentDelete, PERMANENT_OR_TRASH, true)
        }
        CleanupFeature::EmptyTrash
        | CleanupFeature::BrokenPreferences
        | CleanupFeature::MailAttachments
        | CleanupFeature::DevJunk
        | CleanupFeature::PhotoJunk
        | CleanupFeature::MusicJunk
        | CleanupFeature::Installers
        | CleanupFeature::BrowserPrivacy
        | CleanupFeature::PrivacyTraces => {
            policy(DeletionMode::PermanentDelete, PERMANENT_ONLY, false)
        }
        CleanupFeature::SimilarImages
        | CleanupFeature::Duplicates
        | CleanupFeature::Downloads
        | CleanupFeature::Screenshots => policy(DeletionMode::Trash, TRASH_ONLY, true),
        // User decision 2026-11-19: personal files go to the Trash only.
        CleanupFeature::LargeOldFiles | CleanupFeature::SpaceLens => {
            policy(DeletionMode::Trash, TRASH_ONLY, true)
        }
        // User decision 2026-11-27: AI tools' conversations are the user's own: the Trash only.
        CleanupFeature::AiWorkspace => policy(DeletionMode::Trash, TRASH_ONLY, true),
        CleanupFeature::IosBackups => {
            policy(DeletionMode::PermanentDelete, PERMANENT_OR_TRASH, true)
        }
        CleanupFeature::UninstallLeftovers | CleanupFeature::AppReset => {
            policy(DeletionMode::PermanentDelete, PERMANENT_ONLY, true)
        }
        CleanupFeature::Shredder => {
            policy(DeletionMode::PermanentDelete, PERMANENT_OR_SECURE, true)
        }
        CleanupFeature::Malware => policy(DeletionMode::Quarantine, QUARANTINE_ONLY, true),
        CleanupFeature::UniversalBinaries => policy(DeletionMode::Transform, TRANSFORM_ONLY, false),
        CleanupFeature::FreeMemory
        | CleanupFeature::RealtimeProtection
        | CleanupFeature::SpeedAction
        | CleanupFeature::StartupItem
        | CleanupFeature::SystemExtension
        | CleanupFeature::Extension
        | CleanupFeature::Updater
        | CleanupFeature::CloudEvict => {
            policy(DeletionMode::PlatformManaged, PLATFORM_MANAGED_ONLY, false)
        }
    }
}

/// Validate a mode for the generic filesystem-cleanup path.
///
/// Features with quarantine, platform-managed, or transform semantics retain
/// their dedicated authorities even when their policy also permits permanent
/// removal as a separately confirmed specialized action.
pub fn generic_cleanup_mode(
    feature: CleanupFeature,
    requested_mode: DeletionMode,
) -> Result<DeletionMode, CleanupModeError> {
    let policy = deletion_policy(feature);
    if matches!(
        policy.default_mode,
        DeletionMode::Quarantine | DeletionMode::PlatformManaged | DeletionMode::Transform
    ) || !matches!(
        requested_mode,
        DeletionMode::PermanentDelete | DeletionMode::Trash | DeletionMode::SecureDelete
    ) || !policy.allowed_modes.contains(&requested_mode)
    {
        return Err(CleanupModeError::UnsupportedGenericMode);
    }

    Ok(requested_mode)
}

/// Resolve the feature default or a caller-selected alternative, then validate
/// that it is supported by generic filesystem cleanup.
pub fn resolve_cleanup_mode(
    feature: CleanupFeature,
    selected_mode: Option<DeletionMode>,
) -> Result<DeletionMode, CleanupModeError> {
    let policy = deletion_policy(feature);
    generic_cleanup_mode(feature, selected_mode.unwrap_or(policy.default_mode))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_FEATURES: [CleanupFeature; 31] = [
        CleanupFeature::EmptyTrash,
        CleanupFeature::FreeMemory,
        CleanupFeature::BrokenPreferences,
        CleanupFeature::SystemJunk,
        CleanupFeature::MailAttachments,
        CleanupFeature::Duplicates,
        CleanupFeature::SimilarImages,
        CleanupFeature::Downloads,
        CleanupFeature::LargeOldFiles,
        CleanupFeature::SpaceLens,
        CleanupFeature::DevJunk,
        CleanupFeature::PhotoJunk,
        CleanupFeature::MusicJunk,
        CleanupFeature::Screenshots,
        CleanupFeature::Installers,
        CleanupFeature::IosBackups,
        CleanupFeature::UniversalBinaries,
        CleanupFeature::BrowserPrivacy,
        CleanupFeature::PrivacyTraces,
        CleanupFeature::Malware,
        CleanupFeature::RealtimeProtection,
        CleanupFeature::SpeedAction,
        CleanupFeature::StartupItem,
        CleanupFeature::SystemExtension,
        CleanupFeature::Extension,
        CleanupFeature::UninstallLeftovers,
        CleanupFeature::AppReset,
        CleanupFeature::Updater,
        CleanupFeature::CloudEvict,
        CleanupFeature::Shredder,
        CleanupFeature::AiWorkspace,
    ];

    #[test]
    fn every_cleanup_feature_has_one_explicit_policy() {
        for feature in ALL_FEATURES {
            let policy = deletion_policy(feature);
            assert!(
                policy.allowed_modes.contains(&policy.default_mode),
                "{feature:?} default mode must be allowed"
            );
        }
    }

    #[test]
    fn fixed_junk_features_allow_only_permanent_delete() {
        let fixed_junk = [
            (CleanupFeature::EmptyTrash, false),
            (CleanupFeature::BrokenPreferences, false),
            (CleanupFeature::MailAttachments, false),
            (CleanupFeature::DevJunk, false),
            (CleanupFeature::PhotoJunk, false),
            (CleanupFeature::MusicJunk, false),
            (CleanupFeature::Installers, false),
            (CleanupFeature::BrowserPrivacy, false),
            (CleanupFeature::PrivacyTraces, false),
            (CleanupFeature::UninstallLeftovers, true),
            (CleanupFeature::AppReset, true),
        ];

        for (feature, requires_explicit_selection) in fixed_junk {
            let policy = deletion_policy(feature);
            assert_eq!(policy.default_mode, DeletionMode::PermanentDelete);
            assert_eq!(policy.allowed_modes, &[DeletionMode::PermanentDelete]);
            assert_eq!(
                policy.requires_explicit_selection, requires_explicit_selection,
                "{feature:?} explicit-selection requirement changed"
            );
            assert!(
                policy.requires_destructive_confirmation,
                "{feature:?} must require destructive confirmation"
            );
        }
    }

    /// User decision 2026-11-19: caches and logs come back, so they are deleted at once (Trash
    /// would free nothing until it is emptied); still explicitly selected and confirmed.
    #[test]
    fn system_junk_deletes_at_once_and_moves_check_first_items_to_the_trash() {
        let policy = deletion_policy(CleanupFeature::SystemJunk);

        assert_eq!(policy.default_mode, DeletionMode::PermanentDelete);
        assert_eq!(
            policy.allowed_modes,
            &[DeletionMode::PermanentDelete, DeletionMode::Trash]
        );
        assert!(policy.requires_explicit_selection);
        assert!(policy.requires_destructive_confirmation);
        assert_eq!(
            generic_cleanup_mode(CleanupFeature::SystemJunk, DeletionMode::PermanentDelete),
            Ok(DeletionMode::PermanentDelete)
        );
        assert_eq!(
            generic_cleanup_mode(CleanupFeature::SystemJunk, DeletionMode::Trash),
            Ok(DeletionMode::Trash)
        );
        assert_eq!(
            generic_cleanup_mode(CleanupFeature::SystemJunk, DeletionMode::SecureDelete),
            Err(CleanupModeError::UnsupportedGenericMode)
        );
    }

    #[test]
    fn reviewed_file_candidates_require_explicit_selection_and_trash_only() {
        for feature in [
            CleanupFeature::Duplicates,
            CleanupFeature::SimilarImages,
            CleanupFeature::Downloads,
            CleanupFeature::Screenshots,
        ] {
            let policy = deletion_policy(feature);
            assert_eq!(policy.default_mode, DeletionMode::Trash);
            assert_eq!(policy.allowed_modes, &[DeletionMode::Trash]);
            assert!(policy.requires_explicit_selection);
            assert!(policy.requires_destructive_confirmation);
        }
    }

    /// User decision 2026-11-19: personal files go to the Trash only.
    #[test]
    fn personal_file_features_are_trash_only() {
        for feature in [CleanupFeature::LargeOldFiles, CleanupFeature::SpaceLens] {
            let policy = deletion_policy(feature);
            assert_eq!(policy.default_mode, DeletionMode::Trash);
            assert_eq!(policy.allowed_modes, &[DeletionMode::Trash]);
            assert!(policy.requires_explicit_selection);
            assert!(policy.requires_destructive_confirmation);
        }
    }

    #[test]
    fn shredder_is_the_only_feature_that_allows_secure_delete() {
        for feature in ALL_FEATURES {
            let policy = deletion_policy(feature);
            let allows_secure_delete = policy.allowed_modes.contains(&DeletionMode::SecureDelete);
            assert_eq!(
                allows_secure_delete,
                feature == CleanupFeature::Shredder,
                "{feature:?} secure-delete availability changed"
            );
        }

        let shredder = deletion_policy(CleanupFeature::Shredder);
        assert_eq!(shredder.default_mode, DeletionMode::PermanentDelete);
        assert_eq!(
            shredder.allowed_modes,
            &[DeletionMode::PermanentDelete, DeletionMode::SecureDelete]
        );
        assert!(shredder.requires_explicit_selection);
        assert!(shredder.requires_destructive_confirmation);
    }

    #[test]
    fn specialized_features_do_not_allow_generic_filesystem_delete() {
        let specialized_features = [
            (CleanupFeature::FreeMemory, DeletionMode::PlatformManaged),
            (CleanupFeature::UniversalBinaries, DeletionMode::Transform),
            (CleanupFeature::Malware, DeletionMode::Quarantine),
            (
                CleanupFeature::RealtimeProtection,
                DeletionMode::PlatformManaged,
            ),
            (CleanupFeature::SpeedAction, DeletionMode::PlatformManaged),
            (CleanupFeature::StartupItem, DeletionMode::PlatformManaged),
            (
                CleanupFeature::SystemExtension,
                DeletionMode::PlatformManaged,
            ),
            (CleanupFeature::Extension, DeletionMode::PlatformManaged),
            (CleanupFeature::Updater, DeletionMode::PlatformManaged),
            (CleanupFeature::CloudEvict, DeletionMode::PlatformManaged),
        ];

        for (feature, default_mode) in specialized_features {
            let policy = deletion_policy(feature);
            assert_eq!(policy.default_mode, default_mode);
            assert!(
                !policy.allowed_modes.iter().any(|mode| {
                    matches!(
                        mode,
                        DeletionMode::PermanentDelete
                            | DeletionMode::Trash
                            | DeletionMode::SecureDelete
                    )
                }),
                "{feature:?} must not enter generic filesystem cleanup"
            );
            assert_eq!(
                generic_cleanup_mode(feature, default_mode),
                Err(CleanupModeError::UnsupportedGenericMode),
                "{feature:?} must be rejected by generic filesystem cleanup"
            );
        }

        let malware = deletion_policy(CleanupFeature::Malware);
        assert_eq!(malware.allowed_modes, &[DeletionMode::Quarantine]);
        assert_eq!(malware.default_mode, DeletionMode::Quarantine);
        assert!(malware.requires_explicit_selection);
        assert!(malware.requires_destructive_confirmation);
        assert_eq!(
            generic_cleanup_mode(CleanupFeature::Malware, DeletionMode::PermanentDelete),
            Err(CleanupModeError::UnsupportedGenericMode),
            "App Store malware permanent deletion is not a public operation"
        );
    }
}
