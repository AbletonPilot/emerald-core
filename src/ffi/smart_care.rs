use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rand::TryRngCore;

use super::{
    CancellationToken, EmeraldError, FfiDeletionMode, FfiFeature, FfiSmartCareFeatureResult,
    FfiSmartCareFollowUp, FfiSmartCareProgress, FfiSmartCareProgressStage, FfiSmartCareReviewItem,
    FfiSmartCareRunRequest, FfiSmartCareRunResult, FfiSmartCareRunStatus,
};

const OPAQUE_ID_BYTES: usize = 32;
const SMART_CARE_SESSION_TTL: Duration = Duration::from_secs(15 * 60);

pub(crate) struct PreparedSmartCareScan {
    pub(crate) session: StoredSmartCareSession,
    pub(crate) review_items: Vec<FfiSmartCareReviewItem>,
    pub(crate) follow_up_actions: Vec<FfiSmartCareFollowUp>,
    pub(crate) default_selected_logical_bytes: u64,
    pub(crate) reviewable_logical_bytes: u64,
    /// Candidates left out because the user excluded them.
    pub(crate) excluded_count: u64,
}

#[cfg(all(test, target_os = "macos"))]
#[path = "smart_care_apfs_tests.rs"]
mod smart_care_apfs_tests;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum FilesystemIdentity {
    #[cfg(unix)]
    Unix { device: u64, inode: u64 },
    #[cfg(not(unix))]
    CanonicalPath(PathBuf),
}

#[derive(Debug)]
struct ValidatedPath {
    identity_key: FilesystemIdentity,
    verified_identity: crate::cleaner::FileIdentity,
    canonical_path: PathBuf,
    scope_roots: Vec<PathBuf>,
}

#[derive(Debug)]
struct SmartCareCandidate {
    canonical_path: PathBuf,
    logical_bytes: u64,
    reasons: Vec<String>,
    feature: FfiFeature,
    precedence: u8,
    default_selected: bool,
    selectable: bool,
    group_id: Option<String>,
    keeper: bool,
    scope_roots: Vec<PathBuf>,
    verified_identity: crate::cleaner::FileIdentity,
}

enum CandidateIdentitySource {
    DetailedScan,
    TrashSnapshot(Option<crate::cleaner::FileIdentity>),
}

struct CandidateInput {
    path: PathBuf,
    logical_bytes: u64,
    reason: String,
    feature: FfiFeature,
    precedence: u8,
    default_selected: bool,
    selectable: bool,
    group_id: Option<String>,
    keeper: bool,
    extra_scope_root: Option<PathBuf>,
    identity_source: CandidateIdentitySource,
}

struct NormalizedThreat {
    threat: crate::models::protection::ThreatInfo,
    canonical_path: PathBuf,
    logical_bytes: u64,
    reasons: Vec<String>,
    verified_identity: crate::cleaner::FileIdentity,
}

struct SmartCareBuildContext {
    #[cfg(test)]
    fixture_root: Option<PathBuf>,
    #[cfg(test)]
    before_authority_capture: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
}

impl SmartCareBuildContext {
    fn production() -> Self {
        Self {
            #[cfg(test)]
            fixture_root: None,
            #[cfg(test)]
            before_authority_capture: None,
        }
    }

    #[cfg(test)]
    fn fixture(
        root: &Path,
        before_authority_capture: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    ) -> Self {
        Self {
            fixture_root: Some(root.to_path_buf()),
            before_authority_capture,
        }
    }

    #[cfg(test)]
    fn run_capture_hook(&self) {
        if let Some(hook) = &self.before_authority_capture {
            hook();
        }
    }
}

/// Normalize detailed scanner output, capture every filesystem/specialized
/// authority, and derive the FFI-safe review records from that one snapshot.
pub(crate) fn prepare_smart_care_scan(
    scan: &crate::smart_scan::SmartScanResult,
    captured_at: Instant,
) -> Result<PreparedSmartCareScan, EmeraldError> {
    prepare_smart_care_scan_with_context(scan, captured_at, &SmartCareBuildContext::production())
}

fn prepare_smart_care_scan_with_context(
    scan: &crate::smart_scan::SmartScanResult,
    captured_at: Instant,
    context: &SmartCareBuildContext,
) -> Result<PreparedSmartCareScan, EmeraldError> {
    let mut candidates: HashMap<FilesystemIdentity, SmartCareCandidate> = HashMap::new();
    let mut follow_up_actions = Vec::new();

    for file in &scan.junk_files.junk_files {
        let safe = file.is_safe_to_delete && file.category.is_safe_auto_clean();
        merge_candidate(
            &mut candidates,
            CandidateInput {
                path: file.path.clone(),
                logical_bytes: file.size,
                reason: file.category.display_name().into(),
                feature: FfiFeature::SystemJunkClean,
                precedence: if safe { 5 } else { 7 },
                // System Junk is recoverable but never preselected. The user
                // must make an explicit review choice before a Trash move.
                default_selected: false,
                selectable: safe,
                group_id: None,
                keeper: false,
                extra_scope_root: None,
                identity_source: CandidateIdentitySource::DetailedScan,
            },
            context,
        )?;
    }

    for attachment in &scan.mail_attachments {
        let safe = attachment.is_safe_to_delete();
        merge_candidate(
            &mut candidates,
            CandidateInput {
                path: attachment.path.clone(),
                logical_bytes: attachment.size,
                reason: format!("Mail attachment; {}", attachment.recoverability.label()),
                feature: FfiFeature::MailAttachmentsClean,
                precedence: if safe { 5 } else { 7 },
                default_selected: safe,
                selectable: safe,
                group_id: None,
                keeper: false,
                extra_scope_root: None,
                identity_source: CandidateIdentitySource::DetailedScan,
            },
            context,
        )?;
    }

    for browser in &scan.browser_data {
        if browser.is_running {
            follow_up_actions.push(FfiSmartCareFollowUp {
                feature: FfiFeature::BrowserPrivacyClean,
                title: format!("Quit {} to clean privacy data", browser.browser),
                detail: format!(
                    "{} is running; Smart Care will not quit it automatically",
                    browser.browser
                ),
                item_count: browser.data_paths.len() as u64,
                logical_bytes: browser.total_size,
                required_action: FfiDeletionMode::PlatformManaged,
            });
            continue;
        }
        for path in &browser.data_paths {
            let size = path_logical_size(path)?;
            merge_candidate(
                &mut candidates,
                CandidateInput {
                    path: path.clone(),
                    logical_bytes: size,
                    reason: format!("{} privacy data", browser.browser),
                    feature: FfiFeature::BrowserPrivacyClean,
                    precedence: 5,
                    default_selected: true,
                    selectable: true,
                    group_id: None,
                    keeper: false,
                    extra_scope_root: None,
                    identity_source: CandidateIdentitySource::DetailedScan,
                },
                context,
            )?;
        }
    }

    for bin in &scan.trash_bins {
        for entry in &bin.entries {
            merge_candidate(
                &mut candidates,
                CandidateInput {
                    path: entry.path.clone(),
                    logical_bytes: entry.size,
                    reason: "Captured Trash entry".into(),
                    feature: FfiFeature::EmptyTrash,
                    precedence: 6,
                    default_selected: true,
                    selectable: true,
                    group_id: None,
                    keeper: false,
                    extra_scope_root: Some(bin.path.clone()),
                    identity_source: CandidateIdentitySource::TrashSnapshot(entry.identity.clone()),
                },
                context,
            )?;
        }
    }

    for item in &scan.my_clutter.downloads_items {
        merge_candidate(
            &mut candidates,
            CandidateInput {
                path: item.path.clone(),
                logical_bytes: item.size,
                reason: item.reason.clone(),
                feature: FfiFeature::DownloadsClean,
                precedence: 3,
                default_selected: false,
                selectable: true,
                group_id: None,
                keeper: false,
                extra_scope_root: None,
                identity_source: CandidateIdentitySource::DetailedScan,
            },
            context,
        )?;
    }

    for file in &scan.my_clutter.large_files {
        merge_candidate(
            &mut candidates,
            CandidateInput {
                path: file.path.clone(),
                logical_bytes: file.size,
                reason: "Large file".into(),
                feature: FfiFeature::LargeOldFilesClean,
                precedence: 4,
                default_selected: false,
                selectable: true,
                group_id: None,
                keeper: false,
                extra_scope_root: None,
                identity_source: CandidateIdentitySource::DetailedScan,
            },
            context,
        )?;
    }
    for file in &scan.my_clutter.old_files {
        merge_candidate(
            &mut candidates,
            CandidateInput {
                path: file.path.clone(),
                logical_bytes: file.size,
                reason: "Old file".into(),
                feature: FfiFeature::LargeOldFilesClean,
                precedence: 4,
                default_selected: false,
                selectable: true,
                group_id: None,
                keeper: false,
                extra_scope_root: None,
                identity_source: CandidateIdentitySource::DetailedScan,
            },
            context,
        )?;
    }

    let mut photos_count = 0_u64;
    let mut photos_bytes = 0_u64;
    for group in &scan.my_clutter.similar_image_groups {
        let scanner_keeper = group.images.first().map(|image| image.path.as_path());
        let mut group_has_photos_item = false;
        for image in &group.images {
            if is_photos_library_path(&image.path) {
                photos_count += 1;
                group_has_photos_item = true;
                continue;
            }
            if scanner_keeper == Some(image.path.as_path()) {
                continue;
            }
            merge_candidate(
                &mut candidates,
                CandidateInput {
                    path: image.path.clone(),
                    logical_bytes: image.size,
                    reason: "Similar image".into(),
                    feature: FfiFeature::SimilarImagesClean,
                    precedence: 2,
                    default_selected: false,
                    selectable: true,
                    group_id: None,
                    keeper: false,
                    extra_scope_root: None,
                    identity_source: CandidateIdentitySource::DetailedScan,
                },
                context,
            )?;
        }
        if group_has_photos_item {
            photos_bytes = photos_bytes.saturating_add(group.recoverable_size);
        }
    }
    if photos_count > 0 {
        follow_up_actions.push(FfiSmartCareFollowUp {
            feature: FfiFeature::SimilarImagesClean,
            title: "Review similar images in Photos".into(),
            detail: "Photos-library images require Photos-managed deletion".into(),
            item_count: photos_count,
            logical_bytes: photos_bytes,
            required_action: FfiDeletionMode::PlatformManaged,
        });
    }

    for group in &scan.my_clutter.duplicate_groups {
        add_duplicate_group(&mut candidates, group, context)?;
    }

    append_non_file_follow_ups(scan, &mut follow_up_actions);
    let normalized_threats = normalize_threats(&scan.protection.threats, &mut candidates)?;
    // The user's exclusions: file candidates leave the review; detections stay
    // visible but can't be selected (`add_threat_review`).
    let exclusions = crate::cleaner::user_exclusions::current()
        .map_err(|()| EmeraldError::InternalError {
            msg: "Exclusions could not be read; scan again".into(),
        })?
        .map(|snapshot| snapshot.set)
        .unwrap_or_default();
    let before = candidates.len();
    candidates.retain(|_, candidate| !exclusions.touches(&candidate.canonical_path));
    let excluded_count = (before - candidates.len()) as u64;
    let mut ordered: Vec<SmartCareCandidate> = candidates.into_values().collect();
    ordered.sort_by(|left, right| {
        left.precedence
            .cmp(&right.precedence)
            .then_with(|| left.canonical_path.cmp(&right.canonical_path))
    });
    #[cfg(test)]
    context.run_capture_hook();
    revalidate_duplicate_groups(&mut ordered)?;
    let feature_previews = capture_filesystem_previews(&mut ordered)?;

    let mut session = StoredSmartCareSession::empty(captured_at);
    session.feature_previews = feature_previews;

    let mut review_items = Vec::with_capacity(ordered.len() + normalized_threats.len());
    for candidate in ordered {
        let policy = crate::cleaner::deletion_policy(candidate.feature.cleanup_feature());
        let allowed_modes = if candidate.selectable {
            policy
                .allowed_modes
                .iter()
                .copied()
                .map(FfiDeletionMode::from)
                .collect()
        } else {
            Vec::new()
        };
        let item = FfiSmartCareReviewItem {
            id: String::new(),
            feature: candidate.feature,
            title: display_name(&candidate.canonical_path),
            detail: candidate.reasons.join("; "),
            logical_bytes: candidate.logical_bytes,
            default_selected: candidate.default_selected && candidate.selectable,
            allowed_modes,
            default_mode: policy.default_mode.into(),
            requires_explicit_selection: !candidate.selectable
                || policy.requires_explicit_selection,
            group_id: candidate.group_id.clone(),
        };
        let item_id =
            session.insert_review_item(item.clone(), vec![candidate.canonical_path.clone()])?;
        let mut item = item;
        item.id.clone_from(&item_id);
        if candidate.keeper {
            if let Some(group_id) = &candidate.group_id {
                session.duplicate_group_keepers.insert(
                    group_id.clone(),
                    StoredDuplicateKeeper {
                        item_id,
                        identity: candidate.verified_identity,
                    },
                );
            }
        }
        review_items.push(item);
    }

    for threat in &normalized_threats {
        let excluded = exclusions.touches(&threat.canonical_path);
        add_threat_review(&mut session, &mut review_items, threat, excluded)?;
    }

    let default_selected_logical_bytes = review_items
        .iter()
        .filter(|item| item.default_selected)
        .map(|item| item.logical_bytes)
        .sum();
    let reviewable_logical_bytes = review_items
        .iter()
        .filter(|item| !item.allowed_modes.is_empty())
        .map(|item| item.logical_bytes)
        .sum();

    session.has_unresolved_follow_up = !follow_up_actions.is_empty();
    Ok(PreparedSmartCareScan {
        session,
        review_items,
        follow_up_actions,
        default_selected_logical_bytes,
        reviewable_logical_bytes,
        excluded_count,
    })
}

fn merge_candidate(
    candidates: &mut HashMap<FilesystemIdentity, SmartCareCandidate>,
    input: CandidateInput,
    context: &SmartCareBuildContext,
) -> Result<(), EmeraldError> {
    let validated = validate_candidate_path(
        input.feature,
        &input.path,
        input.extra_scope_root.as_deref(),
        context,
    )?;
    let mut input = input;
    if let CandidateIdentitySource::TrashSnapshot(expected) = &input.identity_source {
        if expected.as_ref() != Some(&validated.verified_identity) {
            input.default_selected = false;
            input.selectable = false;
            input
                .reason
                .push_str("; Trash entry identity changed since scan");
        }
    }
    merge_validated_candidate(candidates, input, validated);
    Ok(())
}

fn merge_validated_candidate(
    candidates: &mut HashMap<FilesystemIdentity, SmartCareCandidate>,
    input: CandidateInput,
    validated: ValidatedPath,
) {
    if let Some(existing) = candidates.get_mut(&validated.identity_key) {
        let mut reasons = existing.reasons.clone();
        if !reasons.contains(&input.reason) {
            reasons.push(input.reason.clone());
        }
        if (input.precedence, feature_tie_breaker(input.feature))
            < (existing.precedence, feature_tie_breaker(existing.feature))
        {
            *existing = SmartCareCandidate {
                canonical_path: validated.canonical_path,
                logical_bytes: input.logical_bytes,
                reasons,
                feature: input.feature,
                precedence: input.precedence,
                default_selected: input.default_selected,
                selectable: input.selectable,
                group_id: input.group_id,
                keeper: input.keeper,
                scope_roots: validated.scope_roots,
                verified_identity: validated.verified_identity,
            };
        } else {
            existing.reasons = reasons;
        }
        return;
    }

    candidates.insert(
        validated.identity_key.clone(),
        SmartCareCandidate {
            canonical_path: validated.canonical_path,
            logical_bytes: input.logical_bytes,
            reasons: vec![input.reason],
            feature: input.feature,
            precedence: input.precedence,
            default_selected: input.default_selected,
            selectable: input.selectable,
            group_id: input.group_id,
            keeper: input.keeper,
            scope_roots: validated.scope_roots,
            verified_identity: validated.verified_identity,
        },
    );
}

fn add_duplicate_group(
    candidates: &mut HashMap<FilesystemIdentity, SmartCareCandidate>,
    group: &[PathBuf],
    context: &SmartCareBuildContext,
) -> Result<(), EmeraldError> {
    let mut verified = Vec::new();
    let mut seen = HashSet::new();
    for path in group {
        let validated = validate_candidate_path(FfiFeature::DuplicatesClean, path, None, context)?;
        if seen.insert(validated.identity_key.clone()) {
            verified.push(validated);
        }
    }
    if verified.len() < 2 {
        return Ok(());
    }

    verified.sort_by(|left, right| {
        left.canonical_path
            .to_string_lossy()
            .len()
            .cmp(&right.canonical_path.to_string_lossy().len())
            .then_with(|| left.canonical_path.cmp(&right.canonical_path))
    });
    let group_id = generate_opaque_id("Smart Care duplicate group")?;
    for (index, validated) in verified.into_iter().enumerate() {
        let size = path_logical_size(&validated.canonical_path)?;
        merge_validated_candidate(
            candidates,
            CandidateInput {
                path: validated.canonical_path.clone(),
                logical_bytes: size,
                reason: if index == 0 {
                    "Duplicate file; identity-verified keeper".into()
                } else {
                    "Duplicate file".into()
                },
                feature: FfiFeature::DuplicatesClean,
                precedence: 1,
                default_selected: false,
                selectable: index != 0,
                group_id: Some(group_id.clone()),
                keeper: index == 0,
                extra_scope_root: None,
                identity_source: CandidateIdentitySource::DetailedScan,
            },
            validated,
        );
    }
    Ok(())
}

fn validate_candidate_path(
    feature: FfiFeature,
    path: &Path,
    extra_scope_root: Option<&Path>,
    context: &SmartCareBuildContext,
) -> Result<ValidatedPath, EmeraldError> {
    let lexical_metadata = std::fs::symlink_metadata(path).map_err(|error| {
        EmeraldError::from(crate::cleaner::CleanError::IdentityMismatch {
            path: path.display().to_string(),
            reason: error.to_string(),
        })
    })?;
    if lexical_metadata.file_type().is_symlink() {
        return Err(crate::cleaner::CleanError::UnsupportedTarget {
            path: path.display().to_string(),
            reason: "symlink candidates cannot receive Smart Care authority".into(),
        }
        .into());
    }
    if !lexical_metadata.is_file() && !lexical_metadata.is_dir() {
        return Err(crate::cleaner::CleanError::UnsupportedTarget {
            path: path.display().to_string(),
            reason: "only regular files and directories are supported".into(),
        }
        .into());
    }
    let canonical_path = std::fs::canonicalize(path).map_err(|error| {
        EmeraldError::from(crate::cleaner::CleanError::IdentityMismatch {
            path: path.display().to_string(),
            reason: error.to_string(),
        })
    })?;
    let cleaner = crate::cleaner::Cleaner::new();
    if cleaner.is_protected_path(path) || cleaner.is_protected_path(&canonical_path) {
        return Err(crate::cleaner::CleanError::ProtectedPath {
            path: canonical_path.display().to_string(),
        }
        .into());
    }

    let mut scope_roots = allowed_roots(feature, extra_scope_root, context)?;
    scope_roots.retain(|root| canonical_path.starts_with(root));
    if scope_roots.is_empty() {
        return Err(crate::cleaner::CleanError::ScopeViolation {
            path: canonical_path.display().to_string(),
        }
        .into());
    }

    let verified_metadata = std::fs::symlink_metadata(&canonical_path).map_err(|error| {
        EmeraldError::from(crate::cleaner::CleanError::IdentityMismatch {
            path: canonical_path.display().to_string(),
            reason: error.to_string(),
        })
    })?;
    let verified_identity = crate::cleaner::FileIdentity::from_metadata(&verified_metadata);
    Ok(ValidatedPath {
        identity_key: filesystem_identity(&canonical_path, &verified_metadata),
        verified_identity,
        canonical_path,
        scope_roots,
    })
}

fn filesystem_identity(path: &Path, metadata: &std::fs::Metadata) -> FilesystemIdentity {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        FilesystemIdentity::Unix {
            device: metadata.dev(),
            inode: metadata.ino(),
        }
    }
    #[cfg(not(unix))]
    {
        FilesystemIdentity::CanonicalPath(path.to_path_buf())
    }
}

fn allowed_roots(
    feature: FfiFeature,
    extra_scope_root: Option<&Path>,
    context: &SmartCareBuildContext,
) -> Result<Vec<PathBuf>, EmeraldError> {
    let home = crate::home_dir().ok_or_else(|| EmeraldError::InternalError {
        msg: "Cannot determine home directory".into(),
    })?;
    let mut roots = match feature {
        FfiFeature::SystemJunkClean => vec![
            home.join("Library/Caches"),
            home.join("Library/Logs"),
            home.join("Library/Updates"),
            home.join(".cargo/registry/cache"),
            PathBuf::from("/Library/Caches"),
            PathBuf::from("/Library/Logs"),
            PathBuf::from("/private/var/log"),
        ],
        FfiFeature::MailAttachmentsClean => vec![
            home.join("Library/Mail Downloads"),
            home.join("Library/Containers/com.apple.mail"),
            home.join("Library/Mail"),
        ],
        FfiFeature::BrowserPrivacyClean => vec![home.join("Library")],
        FfiFeature::DownloadsClean => vec![home.join("Downloads")],
        FfiFeature::SimilarImagesClean => vec![
            home.join("Pictures"),
            home.join("Desktop"),
            home.join("Downloads"),
            home.join("Documents"),
        ],
        FfiFeature::DuplicatesClean | FfiFeature::LargeOldFilesClean => vec![
            home.join("Documents"),
            home.join("Desktop"),
            home.join("Pictures"),
            home.join("Music"),
            home.join("Movies"),
            home.join("Downloads"),
        ],
        FfiFeature::EmptyTrash => Vec::new(),
        _ => {
            return Err(EmeraldError::PermissionDenied {
                msg: format!("{feature:?} requires a specialized Smart Care authority"),
            });
        }
    };
    if let Some(extra) = extra_scope_root {
        roots.push(extra.to_path_buf());
    }
    #[cfg(test)]
    if let Some(fixture_root) = &context.fixture_root {
        roots.push(fixture_root.clone());
    }
    #[cfg(not(test))]
    let _ = context;

    let mut canonical = Vec::new();
    for root in roots {
        let Ok(metadata) = std::fs::symlink_metadata(&root) else {
            continue;
        };
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(crate::cleaner::CleanError::InvalidScope {
                path: root.display().to_string(),
                reason: "Smart Care scope root must be a real directory".into(),
            }
            .into());
        }
        let root = std::fs::canonicalize(&root).map_err(|error| {
            EmeraldError::from(crate::cleaner::CleanError::InvalidScope {
                path: root.display().to_string(),
                reason: error.to_string(),
            })
        })?;
        if !canonical.contains(&root) {
            canonical.push(root);
        }
    }
    Ok(canonical)
}

fn capture_filesystem_previews(
    candidates: &mut [SmartCareCandidate],
) -> Result<HashMap<FfiFeature, crate::cleaner::MutationPreview>, EmeraldError> {
    let mut features: Vec<FfiFeature> = candidates
        .iter()
        .filter(|candidate| candidate.selectable)
        .map(|candidate| candidate.feature)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    features.sort_by_key(|feature| feature_tie_breaker(*feature));
    let mut previews = HashMap::new();

    for feature in features {
        let attempts = candidates
            .iter()
            .filter(|candidate| candidate.feature == feature && candidate.selectable)
            .count()
            + 1;
        for _ in 0..attempts {
            let selected: Vec<usize> = candidates
                .iter()
                .enumerate()
                .filter(|(_, candidate)| candidate.feature == feature && candidate.selectable)
                .map(|(index, _)| index)
                .collect();
            if selected.is_empty() {
                break;
            }
            let mut roots = Vec::new();
            for &index in &selected {
                for root in &candidates[index].scope_roots {
                    if !roots.contains(root) {
                        roots.push(root.clone());
                    }
                }
            }
            let scope = crate::cleaner::MutationScope::confined_to_any(roots)
                .map_err(EmeraldError::from)?;
            let approved_candidates: Vec<_> = selected
                .iter()
                .map(|&index| {
                    crate::cleaner::MutationCandidateSnapshot::capture(
                        crate::cleaner::MutationCandidate::new(
                            candidates[index].canonical_path.clone(),
                            candidates[index].logical_bytes,
                        ),
                        candidates[index].verified_identity.clone(),
                    )
                    .map_err(EmeraldError::from)
                })
                .collect::<Result<Vec<_>, _>>()?;
            let operations = allowed_operations(feature)?;
            match crate::cleaner::MutationAuthority::new().capture_preview_matching(
                &approved_candidates,
                &operations,
                scope,
            ) {
                Ok(preview) => {
                    previews.insert(feature, preview);
                    break;
                }
                Err(crate::cleaner::CleanError::IdentityMismatch { path, .. }) => {
                    let mismatch = PathBuf::from(path);
                    let Some(index) = selected
                        .iter()
                        .copied()
                        .find(|&index| candidates[index].canonical_path == mismatch)
                    else {
                        return Err(EmeraldError::InternalError {
                            msg: "Smart Care preview mismatch did not identify a candidate".into(),
                        });
                    };
                    candidates[index].selectable = false;
                    candidates[index].default_selected = false;
                }
                Err(error) => return Err(error.into()),
            }
        }
    }
    Ok(previews)
}

fn revalidate_duplicate_groups(candidates: &mut [SmartCareCandidate]) -> Result<(), EmeraldError> {
    let mut group_ids: Vec<String> = candidates
        .iter()
        .filter_map(|candidate| candidate.group_id.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    group_ids.sort();

    for group_id in group_ids {
        let indices: Vec<usize> = candidates
            .iter()
            .enumerate()
            .filter(|(_, candidate)| candidate.group_id.as_deref() == Some(&group_id))
            .map(|(index, _)| index)
            .collect();
        let mut verified = Vec::new();
        for &index in &indices {
            let candidate = &candidates[index];
            let scope =
                crate::cleaner::MutationScope::confined_to_any(candidate.scope_roots.clone())
                    .map_err(EmeraldError::from)?;
            let mutation_candidate = crate::cleaner::MutationCandidate::new(
                candidate.canonical_path.clone(),
                candidate.logical_bytes,
            );
            match crate::cleaner::MutationAuthority::new().revalidate_candidate_matching(
                &mutation_candidate,
                &candidate.verified_identity,
                scope,
            ) {
                Ok(()) => verified.push(index),
                Err(crate::cleaner::CleanError::IdentityMismatch { .. }) => {
                    candidates[index].selectable = false;
                    candidates[index].default_selected = false;
                    candidates[index].keeper = false;
                    push_reason(
                        &mut candidates[index].reasons,
                        "Duplicate identity changed before authority capture",
                    );
                }
                Err(error) => return Err(error.into()),
            }
        }

        verified.sort_by(|left, right| {
            candidates[*left]
                .canonical_path
                .to_string_lossy()
                .len()
                .cmp(&candidates[*right].canonical_path.to_string_lossy().len())
                .then_with(|| {
                    candidates[*left]
                        .canonical_path
                        .cmp(&candidates[*right].canonical_path)
                })
        });
        let keeper = verified
            .iter()
            .copied()
            .find(|&index| candidates[index].keeper)
            .or_else(|| verified.first().copied());

        for &index in &indices {
            candidates[index].keeper = false;
        }
        if let Some(keeper) = keeper {
            candidates[keeper].keeper = true;
            candidates[keeper].selectable = false;
            candidates[keeper].default_selected = false;
            push_reason(
                &mut candidates[keeper].reasons,
                "Identity-verified duplicate keeper at authority capture",
            );
        }
        if verified.len() < 2 {
            for &index in &indices {
                candidates[index].selectable = false;
                candidates[index].default_selected = false;
            }
        }
    }
    Ok(())
}

fn push_reason(reasons: &mut Vec<String>, reason: &str) {
    if !reasons.iter().any(|existing| existing == reason) {
        reasons.push(reason.into());
    }
}

fn allowed_operations(
    feature: FfiFeature,
) -> Result<Vec<crate::cleaner::MutationOperation>, EmeraldError> {
    use crate::cleaner::{DeletionMode, MutationOperation};
    let policy = crate::cleaner::deletion_policy(feature.cleanup_feature());
    policy
        .allowed_modes
        .iter()
        .map(|mode| match mode {
            DeletionMode::PermanentDelete => Ok(MutationOperation::PermanentDelete),
            DeletionMode::Trash => Ok(MutationOperation::Trash),
            DeletionMode::SecureDelete => Ok(MutationOperation::SecureDelete),
            DeletionMode::Quarantine | DeletionMode::PlatformManaged | DeletionMode::Transform => {
                Err(EmeraldError::PermissionDenied {
                    msg: format!("{feature:?} requires a specialized Smart Care authority"),
                })
            }
        })
        .collect()
}

fn normalize_threats(
    threats: &[crate::models::protection::ThreatInfo],
    candidates: &mut HashMap<FilesystemIdentity, SmartCareCandidate>,
) -> Result<Vec<NormalizedThreat>, EmeraldError> {
    let mut normalized: HashMap<FilesystemIdentity, NormalizedThreat> = HashMap::new();
    for threat in threats {
        let metadata = std::fs::symlink_metadata(&threat.path).map_err(|error| {
            EmeraldError::from(crate::cleaner::CleanError::IdentityMismatch {
                path: threat.path.display().to_string(),
                reason: error.to_string(),
            })
        })?;
        if metadata.file_type().is_symlink() {
            return Err(crate::cleaner::CleanError::UnsupportedTarget {
                path: threat.path.display().to_string(),
                reason: "symlink threats cannot receive quarantine authority".into(),
            }
            .into());
        }
        let canonical_path = std::fs::canonicalize(&threat.path).map_err(|error| {
            EmeraldError::from(crate::cleaner::CleanError::IdentityMismatch {
                path: threat.path.display().to_string(),
                reason: error.to_string(),
            })
        })?;
        let verified_metadata = std::fs::symlink_metadata(&canonical_path).map_err(|error| {
            EmeraldError::from(crate::cleaner::CleanError::IdentityMismatch {
                path: canonical_path.display().to_string(),
                reason: error.to_string(),
            })
        })?;
        let identity = filesystem_identity(&canonical_path, &verified_metadata);
        let verified_identity = crate::cleaner::FileIdentity::from_metadata(&verified_metadata);
        let overlapping = candidates.remove(&identity);
        if let Some(overlapping) = overlapping.as_ref() {
            if overlapping.keeper {
                if let Some(group_id) = overlapping.group_id.as_deref() {
                    let promoted = candidates
                        .iter()
                        .filter(|(_, candidate)| candidate.group_id.as_deref() == Some(group_id))
                        .min_by(|(_, left), (_, right)| {
                            left.canonical_path
                                .to_string_lossy()
                                .len()
                                .cmp(&right.canonical_path.to_string_lossy().len())
                                .then_with(|| left.canonical_path.cmp(&right.canonical_path))
                        })
                        .map(|(identity, _)| identity.clone());
                    if let Some(promoted) = promoted {
                        let promoted = candidates
                            .get_mut(&promoted)
                            .expect("promoted duplicate identity remains in candidate map");
                        promoted.keeper = true;
                        promoted.selectable = false;
                        promoted.default_selected = false;
                        if !promoted
                            .reasons
                            .contains(&"Identity-verified keeper after threat quarantine".into())
                        {
                            promoted
                                .reasons
                                .push("Identity-verified keeper after threat quarantine".into());
                        }
                    }
                }
            }
        }
        if let Some(existing) = normalized.get_mut(&identity) {
            if let Some(overlapping) = overlapping {
                for reason in overlapping.reasons {
                    if !existing.reasons.contains(&reason) {
                        existing.reasons.push(reason);
                    }
                }
            }
            continue;
        }
        let logical_bytes = path_logical_size(&canonical_path)?;
        let mut normalized_threat = threat.clone();
        normalized_threat.path.clone_from(&canonical_path);
        normalized.insert(
            identity,
            NormalizedThreat {
                threat: normalized_threat,
                canonical_path,
                logical_bytes,
                reasons: overlapping.map_or_else(Vec::new, |candidate| candidate.reasons),
                verified_identity,
            },
        );
    }
    let mut normalized: Vec<_> = normalized.into_values().collect();
    normalized.sort_by(|left, right| left.canonical_path.cmp(&right.canonical_path));
    Ok(normalized)
}

fn add_threat_review(
    session: &mut StoredSmartCareSession,
    review_items: &mut Vec<FfiSmartCareReviewItem>,
    normalized: &NormalizedThreat,
    excluded: bool,
) -> Result<(), EmeraldError> {
    let policy = crate::cleaner::deletion_policy(crate::cleaner::CleanupFeature::Malware);
    let threat = &normalized.threat;
    let preview = match crate::protection::quarantine::prepare_threat_remediation_matching(
        threat,
        &normalized.verified_identity,
    ) {
        Ok(preview) => Some(preview),
        Err(error) => match error.downcast::<crate::cleaner::CleanError>() {
            Ok(crate::cleaner::CleanError::IdentityMismatch { .. }) => None,
            Ok(error) => return Err(EmeraldError::from(error)),
            Err(error) => return Err(EmeraldError::from(error)),
        },
    };
    let selectable = preview.is_some() && !excluded;
    let mut detail = vec![
        threat.threat_name.clone(),
        format!("severity {}", threat.severity),
    ];
    detail.extend(normalized.reasons.iter().cloned());
    if excluded {
        detail.push("Excluded by you: shown, not quarantined".into());
    }
    let item = FfiSmartCareReviewItem {
        id: String::new(),
        feature: FfiFeature::MalwareHandleThreat,
        title: display_name(&normalized.canonical_path),
        detail: detail.join("; "),
        logical_bytes: normalized.logical_bytes,
        default_selected: selectable,
        allowed_modes: if selectable {
            policy
                .allowed_modes
                .iter()
                .copied()
                .map(FfiDeletionMode::from)
                .collect()
        } else {
            Vec::new()
        },
        default_mode: policy.default_mode.into(),
        requires_explicit_selection: !selectable || policy.requires_explicit_selection,
        group_id: None,
    };
    let item_id =
        session.insert_review_item(item.clone(), vec![normalized.canonical_path.clone()])?;
    if let Some(preview) = preview {
        session.specialized_action_capabilities.insert(
            item_id.clone(),
            StoredSmartCareSpecializedCapability::ThreatRemediation(preview),
        );
    }
    let mut item = item;
    item.id = item_id;
    review_items.push(item);
    Ok(())
}

fn append_non_file_follow_ups(
    scan: &crate::smart_scan::SmartScanResult,
    actions: &mut Vec<FfiSmartCareFollowUp>,
) {
    if !scan.speed_diagnosis.recommendations.is_empty() {
        actions.push(FfiSmartCareFollowUp {
            feature: FfiFeature::SpeedActionExecute,
            title: "Review speed recommendations".into(),
            detail: "Speed actions require a separate platform workflow".into(),
            item_count: scan.speed_diagnosis.recommendations.len() as u64,
            logical_bytes: 0,
            required_action: FfiDeletionMode::PlatformManaged,
        });
    }
    let app_count = scan
        .applications
        .updatable_count
        .saturating_add(scan.applications.unused_apps.len())
        .saturating_add(scan.applications.outdated_apps.len());
    if app_count > 0 {
        actions.push(FfiSmartCareFollowUp {
            feature: FfiFeature::UpdaterBulkUpdate,
            title: "Review application recommendations".into(),
            detail: "Application updates and removals require a separate review".into(),
            item_count: app_count as u64,
            logical_bytes: 0,
            required_action: FfiDeletionMode::PlatformManaged,
        });
    }
    if let Some(cloud) = &scan.cloud_summary {
        if cloud.total_reclaimable_size > 0 {
            actions.push(FfiSmartCareFollowUp {
                feature: FfiFeature::CloudEvict,
                title: "Review cloud storage".into(),
                detail: "Cloud eviction requires its provider-specific workflow".into(),
                item_count: cloud
                    .total_large_files
                    .saturating_add(cloud.total_old_files) as u64,
                logical_bytes: cloud.total_reclaimable_size,
                required_action: FfiDeletionMode::PlatformManaged,
            });
        }
    }
}

fn is_photos_library_path(path: &Path) -> bool {
    fn has_photos_component(path: &Path) -> bool {
        path.components().any(|component| {
            component
                .as_os_str()
                .to_string_lossy()
                .to_ascii_lowercase()
                .ends_with(".photoslibrary")
        })
    }
    has_photos_component(path)
        || std::fs::canonicalize(path)
            .map(|canonical| has_photos_component(&canonical))
            .unwrap_or(false)
}

fn path_logical_size(path: &Path) -> Result<u64, EmeraldError> {
    let metadata = std::fs::symlink_metadata(path).map_err(|error| {
        EmeraldError::from(crate::cleaner::CleanError::IdentityMismatch {
            path: path.display().to_string(),
            reason: error.to_string(),
        })
    })?;
    Ok(if metadata.is_dir() {
        crate::utils::calculate_dir_size(path)
    } else {
        metadata.len()
    })
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Filesystem item".into())
}

fn feature_tie_breaker(feature: FfiFeature) -> u8 {
    match feature {
        FfiFeature::DuplicatesClean => 0,
        FfiFeature::SimilarImagesClean => 1,
        FfiFeature::DownloadsClean => 2,
        FfiFeature::LargeOldFilesClean => 3,
        FfiFeature::SystemJunkClean => 4,
        FfiFeature::MailAttachmentsClean => 5,
        FfiFeature::BrowserPrivacyClean => 6,
        FfiFeature::EmptyTrash => 7,
        _ => 255,
    }
}

/// The mutation authority captured for one specialized (non-filesystem-delete)
/// Smart Care item. More variants are added as their domain previews are wired
/// into review construction.
#[allow(dead_code)]
pub(crate) enum StoredSmartCareSpecializedCapability {
    ThreatRemediation(crate::protection::quarantine::ThreatRemediationPreview),
}

/// Stable keeper evidence retained for Task 3 selection validation. The item
/// ID resolves the canonical target inside this same opaque session; neither
/// the identity nor a raw path crosses FFI.
#[allow(dead_code)]
pub(crate) struct StoredDuplicateKeeper {
    pub(crate) item_id: String,
    pub(crate) identity: crate::cleaner::FileIdentity,
}

/// One scanner-time Smart Care snapshot. None of these authority-bearing
/// fields cross the FFI boundary; Swift receives only opaque IDs and display
/// records derived from them.
#[allow(dead_code)]
pub(crate) struct StoredSmartCareSession {
    token: String,
    pub(crate) captured_at: Instant,
    pub(crate) review_items: HashMap<String, FfiSmartCareReviewItem>,
    canonical_targets: HashMap<String, Vec<PathBuf>>,
    pub(crate) feature_previews: HashMap<FfiFeature, crate::cleaner::MutationPreview>,
    pub(crate) duplicate_group_keepers: HashMap<String, StoredDuplicateKeeper>,
    pub(crate) specialized_action_capabilities:
        HashMap<String, StoredSmartCareSpecializedCapability>,
    has_unresolved_follow_up: bool,
}

impl StoredSmartCareSession {
    pub(crate) fn empty(captured_at: Instant) -> Self {
        Self {
            token: String::new(),
            captured_at,
            review_items: HashMap::new(),
            canonical_targets: HashMap::new(),
            feature_previews: HashMap::new(),
            duplicate_group_keepers: HashMap::new(),
            specialized_action_capabilities: HashMap::new(),
            has_unresolved_follow_up: false,
        }
    }

    #[allow(dead_code)] // Consumed by Task 2's review derivation.
    pub(crate) fn insert_review_item(
        &mut self,
        mut item: FfiSmartCareReviewItem,
        canonical_targets: Vec<PathBuf>,
    ) -> Result<String, EmeraldError> {
        let item_id = generate_opaque_id("Smart Care review item")?;
        item.id.clone_from(&item_id);
        self.review_items.insert(item_id.clone(), item);
        self.canonical_targets
            .insert(item_id.clone(), canonical_targets);
        Ok(item_id)
    }

    #[allow(dead_code)] // Consumed by Task 3's selection validation.
    pub(crate) fn canonical_targets_for_item(&self, item_id: &str) -> Option<&[PathBuf]> {
        self.canonical_targets.get(item_id).map(Vec::as_slice)
    }
}

/// Single-slot store: each engine has at most one current Smart Care session.
#[derive(Default)]
pub(crate) struct SmartCareSessionStore {
    state: Mutex<SmartCareSessionState>,
}

#[derive(Default)]
struct SmartCareSessionState {
    latest_scan_generation: u64,
    current: Option<StoredSmartCareSession>,
}

#[derive(Clone, Copy)]
pub(crate) struct SmartCareScanGeneration(u64);

impl SmartCareSessionState {
    fn begin_scan(&mut self) -> SmartCareScanGeneration {
        self.latest_scan_generation = self.latest_scan_generation.wrapping_add(1);
        self.current = None;
        SmartCareScanGeneration(self.latest_scan_generation)
    }
}

impl SmartCareSessionStore {
    #[allow(dead_code)] // Required revocation transition; Task 3 wires run cancellation.
    pub(crate) fn invalidate(&self) {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .begin_scan();
    }

    pub(crate) fn begin_scan(&self) -> SmartCareScanGeneration {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .begin_scan()
    }

    #[allow(dead_code)] // Required base transition retained for non-scan session tests.
    pub(crate) fn install(
        &self,
        mut session: StoredSmartCareSession,
    ) -> Result<String, EmeraldError> {
        let token = generate_opaque_id("Smart Care session")?;
        session.token.clone_from(&token);
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.current = Some(session);
        Ok(token)
    }

    pub(crate) fn install_for_scan(
        &self,
        generation: SmartCareScanGeneration,
        mut session: StoredSmartCareSession,
        cancelled: &AtomicBool,
    ) -> Result<String, EmeraldError> {
        let token = generate_opaque_id("Smart Care session")?;
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if generation.0 != state.latest_scan_generation {
            return Err(scan_superseded());
        }
        // This load is the publication linearization point: cancellation that
        // precedes it prevents authority installation; cancellation after it
        // races after the completed scan publication.
        if cancelled.load(Ordering::SeqCst) {
            return Err(scan_cancelled());
        }
        session.token.clone_from(&token);
        state.current = Some(session);
        Ok(token)
    }

    #[allow(dead_code)] // Consumed by Task 3's run entry point.
    pub(crate) fn take_for_run(
        &self,
        token: &str,
        ttl: Duration,
    ) -> Result<StoredSmartCareSession, EmeraldError> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let token_matches = state
            .current
            .as_ref()
            .is_some_and(|session| session.token == token);
        if !token_matches {
            return Err(session_unavailable());
        }
        let session = state
            .current
            .take()
            .expect("matching session exists while the store lock is held");
        if session.captured_at.elapsed() > ttl {
            return Err(session_unavailable());
        }
        Ok(session)
    }
}

fn scan_superseded() -> EmeraldError {
    EmeraldError::ScanFailed {
        msg: "Smart Care scan was superseded by a newer scan".into(),
    }
}

fn scan_cancelled() -> EmeraldError {
    EmeraldError::ScanFailed {
        msg: "Smart Care scan was cancelled before publication".into(),
    }
}

fn generate_opaque_id(kind: &str) -> Result<String, EmeraldError> {
    let mut random = [0_u8; OPAQUE_ID_BYTES];
    rand::rngs::OsRng
        .try_fill_bytes(&mut random)
        .map_err(|error| EmeraldError::InternalError {
            msg: format!("could not create {kind} identifier: {error}"),
        })?;
    Ok(hex::encode(random))
}

#[allow(dead_code)] // Used with the staged take_for_run contract above.
fn session_unavailable() -> EmeraldError {
    EmeraldError::PermissionDenied {
        msg: "Smart Care session is missing, expired, invalidated, or already used; scan again"
            .into(),
    }
}

/// Produce an FFI-safe per-item error without reflecting a local path or a
/// domain error's potentially path-bearing message back to the UI.
#[allow(dead_code)] // Consumed by Task 3's structured result mapping.
pub(crate) fn public_item_error(item_id: &str, _error: &dyn std::fmt::Display) -> String {
    format!("Smart Care item {item_id} could not be completed")
}

pub(crate) struct SmartCareRunContext<'a> {
    activity_log: &'a crate::activity::ActivityLog,
    quarantine_home: Option<PathBuf>,
    #[cfg(test)]
    fixture_trash: Option<PathBuf>,
}

impl<'a> SmartCareRunContext<'a> {
    pub(crate) fn production(activity_log: &'a crate::activity::ActivityLog) -> Self {
        Self {
            activity_log,
            quarantine_home: crate::protection::quarantine::quarantine_home(),
            #[cfg(test)]
            fixture_trash: None,
        }
    }

    #[cfg(test)]
    fn fixture(fixture_root: &Path, activity_log: &'a crate::activity::ActivityLog) -> Self {
        Self {
            activity_log,
            quarantine_home: Some(
                fixture_root
                    .canonicalize()
                    .expect("Smart Care fixture root must be canonicalizable"),
            ),
            fixture_trash: None,
        }
    }

    #[cfg(test)]
    fn fixture_with_trash(
        fixture_root: &Path,
        fixture_trash: &Path,
        activity_log: &'a crate::activity::ActivityLog,
    ) -> Self {
        Self {
            activity_log,
            quarantine_home: Some(fixture_root.canonicalize().unwrap()),
            fixture_trash: Some(fixture_trash.canonicalize().unwrap()),
        }
    }
}

#[derive(Debug)]
struct ValidatedSmartCareSelection {
    item: FfiSmartCareReviewItem,
    paths: Vec<PathBuf>,
    mode: crate::cleaner::DeletionMode,
}

#[derive(Debug)]
struct SmartCareFeatureAccumulator {
    feature: FfiFeature,
    succeeded: u64,
    failed: u64,
    skipped: u64,
    logical_bytes_removed: u64,
    bytes_ready_to_reclaim: u64,
    successful_trash_moves: u64,
    retained_recovery: bool,
    public_errors: Vec<String>,
    local_details: Vec<String>,
    modes: HashSet<crate::cleaner::DeletionMode>,
    cancelled: bool,
}

impl SmartCareFeatureAccumulator {
    fn new(feature: FfiFeature) -> Self {
        Self {
            feature,
            succeeded: 0,
            failed: 0,
            skipped: 0,
            logical_bytes_removed: 0,
            bytes_ready_to_reclaim: 0,
            successful_trash_moves: 0,
            retained_recovery: false,
            public_errors: Vec::new(),
            local_details: Vec::new(),
            modes: HashSet::new(),
            cancelled: false,
        }
    }

    fn status(&self) -> FfiSmartCareRunStatus {
        if self.cancelled {
            FfiSmartCareRunStatus::Cancelled
        } else if self.failed > 0 && self.succeeded > 0 {
            FfiSmartCareRunStatus::PartialFailure
        } else if self.failed > 0 {
            FfiSmartCareRunStatus::Failed
        } else if self.succeeded > 0 {
            FfiSmartCareRunStatus::Succeeded
        } else {
            FfiSmartCareRunStatus::Skipped
        }
    }
}

pub(crate) fn run_smart_care_request_with_context<F>(
    store: &SmartCareSessionStore,
    request: FfiSmartCareRunRequest,
    context: &SmartCareRunContext<'_>,
    cancel_token: &CancellationToken,
    mut progress: F,
) -> Result<FfiSmartCareRunResult, EmeraldError>
where
    F: FnMut(FfiSmartCareProgress),
{
    let started = Instant::now();
    let session = store.take_for_run(&request.token, SMART_CARE_SESSION_TTL)?;
    let total_targets = request.selections.len() as u64;
    progress(FfiSmartCareProgress {
        stage: FfiSmartCareProgressStage::Validating,
        feature: None,
        completed_targets: 0,
        total_targets,
        percentage: 0.0,
        message: "Validating reviewed Smart Care selections".into(),
    });
    let selections = validate_smart_care_selections(&session, request.selections)?;
    if selections.is_empty() {
        let requires_follow_up = session.has_unresolved_follow_up;
        return Ok(FfiSmartCareRunResult {
            status: if requires_follow_up {
                FfiSmartCareRunStatus::RequiresFollowUp
            } else {
                FfiSmartCareRunStatus::Skipped
            },
            feature_results: Vec::new(),
            logical_bytes_removed: 0,
            available_capacity_delta: 0,
            available_capacity_measured: false,
            bytes_ready_to_reclaim: 0,
            requires_follow_up,
            duration_ms: started.elapsed().as_millis() as u64,
        });
    }

    execute_validated_smart_care(
        session,
        selections,
        context,
        cancel_token,
        started,
        &mut progress,
    )
}

fn validate_smart_care_selections(
    session: &StoredSmartCareSession,
    requested: Vec<super::FfiSmartCareSelection>,
) -> Result<Vec<ValidatedSmartCareSelection>, EmeraldError> {
    let mut ids = HashSet::new();
    let mut targets = BTreeSet::new();
    let mut selected_groups = HashSet::new();
    let mut validated = Vec::with_capacity(requested.len());
    for selection in requested {
        if !ids.insert(selection.item_id.clone()) {
            return Err(invalid_selection(
                "a review item was submitted more than once",
            ));
        }
        let item = session
            .review_items
            .get(&selection.item_id)
            .ok_or_else(|| invalid_selection("a review item does not belong to this session"))?;
        if item.allowed_modes.is_empty() {
            return Err(invalid_selection(
                "an unselectable review item was submitted",
            ));
        }
        if !item.allowed_modes.contains(&selection.mode) {
            return Err(invalid_selection(
                "a requested deletion mode was not reviewed",
            ));
        }
        if session
            .duplicate_group_keepers
            .values()
            .any(|keeper| keeper.item_id == selection.item_id)
        {
            return Err(invalid_selection("a duplicate keeper cannot be removed"));
        }
        if let Some(group_id) = &item.group_id {
            selected_groups.insert(group_id.clone());
        }
        let paths = session
            .canonical_targets_for_item(&selection.item_id)
            .ok_or_else(|| invalid_selection("review authority is unavailable"))?
            .to_vec();
        if paths.is_empty() || paths.iter().any(|path| !targets.insert(path.clone())) {
            return Err(invalid_selection(
                "two selections resolve to the same target",
            ));
        }
        validated.push(ValidatedSmartCareSelection {
            item: item.clone(),
            paths,
            mode: deletion_mode(selection.mode),
        });
    }

    for group_id in selected_groups {
        let keeper = session
            .duplicate_group_keepers
            .get(&group_id)
            .ok_or_else(|| invalid_selection("duplicate keeper evidence is unavailable"))?;
        let keeper_path = session
            .canonical_targets_for_item(&keeper.item_id)
            .and_then(|paths| paths.first())
            .ok_or_else(|| invalid_selection("duplicate keeper target is unavailable"))?;
        let current = crate::cleaner::FileIdentity::capture(keeper_path)
            .map_err(|_| invalid_selection("duplicate keeper identity changed"))?;
        if current != keeper.identity {
            return Err(invalid_selection("duplicate keeper identity changed"));
        }
    }

    validated.sort_by(|left, right| {
        execution_order(left.item.feature)
            .cmp(&execution_order(right.item.feature))
            .then_with(|| left.paths.cmp(&right.paths))
            .then_with(|| left.item.id.cmp(&right.item.id))
    });
    Ok(validated)
}

fn execute_validated_smart_care<F>(
    mut session: StoredSmartCareSession,
    selections: Vec<ValidatedSmartCareSelection>,
    context: &SmartCareRunContext<'_>,
    cancel_token: &CancellationToken,
    started: Instant,
    progress: &mut F,
) -> Result<FfiSmartCareRunResult, EmeraldError>
where
    F: FnMut(FfiSmartCareProgress),
{
    let mut capacity_paths: Vec<PathBuf> = selections
        .iter()
        .flat_map(|selection| selection.paths.iter().cloned())
        .collect();
    if selections
        .iter()
        .any(|selection| selection.item.feature == FfiFeature::MalwareHandleThreat)
    {
        if let Some(home) = &context.quarantine_home {
            capacity_paths.push(home.clone());
        }
    }
    let capacity_before = crate::cleaner::MutationAuthority::capture_capacity(
        capacity_paths.iter().map(PathBuf::as_path),
    );
    let total_targets = selections
        .iter()
        .map(|selection| selection.paths.len() as u64)
        .sum();
    let mut completed_targets = 0_u64;
    let mut accumulators = Vec::<SmartCareFeatureAccumulator>::new();
    for selection in &selections {
        if !accumulators
            .iter()
            .any(|result| result.feature == selection.item.feature)
        {
            accumulators.push(SmartCareFeatureAccumulator::new(selection.item.feature));
        }
    }
    let mut cancelled = false;
    let mut skip_from = None;

    for (index, selection) in selections.iter().enumerate() {
        let accumulator = accumulators
            .iter_mut()
            .find(|result| result.feature == selection.item.feature)
            .expect("selected feature accumulator exists");
        accumulator.modes.insert(selection.mode);
        if cancel_token.is_cancelled() {
            cancelled = true;
            accumulator.cancelled = true;
            skip_from = Some(index);
            break;
        }
        progress(FfiSmartCareProgress {
            stage: FfiSmartCareProgressStage::Executing,
            feature: Some(selection.item.feature),
            completed_targets,
            total_targets,
            percentage: percentage(completed_targets, total_targets),
            message: format!("Running {:?}", selection.item.feature),
        });

        let outcome = if selection.item.feature == FfiFeature::MalwareHandleThreat {
            execute_threat_selection(
                &mut session,
                selection,
                context.quarantine_home.as_deref(),
                cancel_token,
            )
        } else {
            execute_filesystem_selection(&session, selection, context, cancel_token)
        };

        accumulator.succeeded = accumulator.succeeded.saturating_add(outcome.succeeded);
        accumulator.failed = accumulator.failed.saturating_add(outcome.failed);
        accumulator.skipped = accumulator.skipped.saturating_add(outcome.skipped);
        accumulator.logical_bytes_removed = accumulator
            .logical_bytes_removed
            .saturating_add(outcome.logical_bytes_removed);
        accumulator.bytes_ready_to_reclaim = accumulator
            .bytes_ready_to_reclaim
            .saturating_add(outcome.bytes_ready_to_reclaim);
        if selection.mode == crate::cleaner::DeletionMode::Trash {
            accumulator.successful_trash_moves = accumulator
                .successful_trash_moves
                .saturating_add(outcome.succeeded);
        }
        if outcome.requires_recovery {
            accumulator.retained_recovery = true;
        }
        if let Some(path) = outcome.retained_recovery_path {
            accumulator.local_details.push(format!(
                "retained cleanup recovery artifact: {}",
                path.display()
            ));
        }
        completed_targets = completed_targets.saturating_add(outcome.succeeded);
        if let Some(detail) = outcome.detail {
            if !matches!(outcome.terminal, TargetExecutionTerminal::Cancelled) {
                accumulator
                    .public_errors
                    .push(public_item_error(&selection.item.id, &detail));
            }
            accumulator.local_details.push(detail);
        }
        match outcome.terminal {
            TargetExecutionTerminal::Completed | TargetExecutionTerminal::OrdinaryFailure => {}
            TargetExecutionTerminal::CriticalFailure => {
                skip_from = Some(index + 1);
                break;
            }
            TargetExecutionTerminal::Cancelled => {
                cancelled = true;
                accumulator.cancelled = true;
                skip_from = Some(index + 1);
                break;
            }
        }
    }

    if let Some(first_skipped) = skip_from {
        for selection in selections.iter().skip(first_skipped) {
            let accumulator = accumulators
                .iter_mut()
                .find(|result| result.feature == selection.item.feature)
                .expect("selected feature accumulator exists");
            accumulator.skipped = accumulator
                .skipped
                .saturating_add(selection.paths.len() as u64);
        }
    }

    let available_capacity_delta = capacity_before
        .as_ref()
        .and_then(|snapshot| snapshot.available_delta());
    let logical_bytes_removed = accumulators
        .iter()
        .map(|result| result.logical_bytes_removed)
        .sum();
    let bytes_ready_to_reclaim = accumulators
        .iter()
        .map(|result| result.bytes_ready_to_reclaim)
        .sum();
    let any_failed = accumulators.iter().any(|result| result.failed > 0);
    let any_succeeded = accumulators.iter().any(|result| result.succeeded > 0);
    let requires_follow_up = session.has_unresolved_follow_up
        || accumulators
            .iter()
            .any(|result| result.successful_trash_moves > 0 || result.retained_recovery);
    let status = if cancelled {
        FfiSmartCareRunStatus::Cancelled
    } else if any_failed && any_succeeded {
        FfiSmartCareRunStatus::PartialFailure
    } else if any_failed {
        FfiSmartCareRunStatus::Failed
    } else {
        FfiSmartCareRunStatus::Succeeded
    };

    for accumulator in &accumulators {
        record_smart_care_feature_activity(context.activity_log, accumulator);
    }
    if status == FfiSmartCareRunStatus::Succeeded {
        progress(FfiSmartCareProgress {
            stage: FfiSmartCareProgressStage::Completed,
            feature: None,
            completed_targets,
            total_targets,
            percentage: 100.0,
            message: "Smart Care run completed".into(),
        });
    }

    let feature_results = accumulators
        .into_iter()
        .map(|result| FfiSmartCareFeatureResult {
            feature: result.feature,
            status: result.status(),
            succeeded: result.succeeded,
            failed: result.failed,
            skipped: result.skipped,
            logical_bytes_removed: result.logical_bytes_removed,
            bytes_ready_to_reclaim: result.bytes_ready_to_reclaim,
            public_errors: result.public_errors,
        })
        .collect();
    Ok(FfiSmartCareRunResult {
        status,
        feature_results,
        logical_bytes_removed,
        available_capacity_delta: available_capacity_delta.unwrap_or(0),
        available_capacity_measured: available_capacity_delta.is_some(),
        bytes_ready_to_reclaim,
        requires_follow_up,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

#[derive(Clone, Copy)]
enum TargetExecutionTerminal {
    Completed,
    OrdinaryFailure,
    CriticalFailure,
    Cancelled,
}

struct TargetExecution {
    terminal: TargetExecutionTerminal,
    succeeded: u64,
    failed: u64,
    skipped: u64,
    logical_bytes_removed: u64,
    bytes_ready_to_reclaim: u64,
    detail: Option<String>,
    retained_recovery_path: Option<PathBuf>,
    requires_recovery: bool,
}

fn execute_filesystem_selection(
    session: &StoredSmartCareSession,
    selection: &ValidatedSmartCareSelection,
    context: &SmartCareRunContext<'_>,
    cancel_token: &CancellationToken,
) -> TargetExecution {
    let Some(preview) = session.feature_previews.get(&selection.item.feature) else {
        return failed_target_execution(
            TargetExecutionTerminal::CriticalFailure,
            selection.paths.len() as u64,
            format!(
                "review item {} has no stored mutation preview",
                selection.item.id
            ),
        );
    };
    let operation = match selection.mode {
        crate::cleaner::DeletionMode::PermanentDelete => {
            crate::cleaner::MutationOperation::PermanentDelete
        }
        crate::cleaner::DeletionMode::Trash => crate::cleaner::MutationOperation::Trash,
        crate::cleaner::DeletionMode::SecureDelete => {
            crate::cleaner::MutationOperation::SecureDelete
        }
        _ => {
            return failed_target_execution(
                TargetExecutionTerminal::CriticalFailure,
                selection.paths.len() as u64,
                format!(
                    "review item {} requested a non-filesystem operation",
                    selection.item.id
                ),
            );
        }
    };
    let authority = crate::cleaner::MutationAuthority::new();
    let plan = match authority.approve_preview(preview, &selection.paths, operation) {
        Ok(plan) => plan,
        Err(error) => {
            return failed_target_execution(
                classify_clean_error(&error),
                selection.paths.len() as u64,
                error.to_string(),
            )
        }
    };
    #[cfg(test)]
    let outcome = if operation == crate::cleaner::MutationOperation::Trash {
        if let Some(fixture_trash) = context.fixture_trash.as_deref() {
            authority.execute_with_outcome_to_fixture_trash(
                plan,
                |_, _, _| {},
                || cancel_token.is_cancelled(),
                fixture_trash,
            )
        } else {
            authority.execute_with_outcome(plan, |_, _, _| {}, || cancel_token.is_cancelled())
        }
    } else {
        authority.execute_with_outcome(plan, |_, _, _| {}, || cancel_token.is_cancelled())
    };
    #[cfg(not(test))]
    let outcome = {
        let _ = context;
        authority.execute_with_outcome(plan, |_, _, _| {}, || cancel_token.is_cancelled())
    };
    let result = outcome.result;
    let retained_recovery_path = outcome.retained_recovery_path;
    let retained_recovery = retained_recovery_path.is_some();
    let remaining = result.planned_files.saturating_sub(result.files_deleted);
    let (terminal, failed) = match outcome.terminal {
        crate::cleaner::MutationExecutionTerminal::Completed if result.errors.is_empty() => {
            (TargetExecutionTerminal::Completed, 0)
        }
        crate::cleaner::MutationExecutionTerminal::Completed
        | crate::cleaner::MutationExecutionTerminal::OrdinaryFailure => {
            (TargetExecutionTerminal::OrdinaryFailure, remaining.min(1))
        }
        crate::cleaner::MutationExecutionTerminal::Cancelled { target_started } => (
            TargetExecutionTerminal::Cancelled,
            u64::from(target_started).min(remaining),
        ),
        crate::cleaner::MutationExecutionTerminal::Critical(error) => {
            return TargetExecution {
                terminal: TargetExecutionTerminal::CriticalFailure,
                succeeded: result.files_deleted,
                failed: remaining.min(1),
                skipped: remaining.saturating_sub(1),
                logical_bytes_removed: result.logical_bytes_removed,
                bytes_ready_to_reclaim: result.bytes_ready_to_reclaim,
                detail: Some(clean_error_detail(&error)),
                retained_recovery_path,
                requires_recovery: retained_recovery
                    || matches!(error, crate::cleaner::CleanError::RecoveryRequired),
            };
        }
    };
    TargetExecution {
        terminal,
        succeeded: result.files_deleted,
        failed,
        skipped: remaining.saturating_sub(failed),
        logical_bytes_removed: result.logical_bytes_removed,
        bytes_ready_to_reclaim: result.bytes_ready_to_reclaim,
        detail: (!result.errors.is_empty())
            .then(|| result.errors.join("; "))
            .or_else(|| {
                matches!(terminal, TargetExecutionTerminal::Cancelled)
                    .then(|| "filesystem mutation was cancelled".into())
            }),
        retained_recovery_path,
        requires_recovery: retained_recovery,
    }
}

fn execute_threat_selection(
    session: &mut StoredSmartCareSession,
    selection: &ValidatedSmartCareSelection,
    quarantine_home: Option<&Path>,
    cancel_token: &CancellationToken,
) -> TargetExecution {
    let Some(StoredSmartCareSpecializedCapability::ThreatRemediation(preview)) = session
        .specialized_action_capabilities
        .remove(&selection.item.id)
    else {
        return failed_target_execution(
            TargetExecutionTerminal::CriticalFailure,
            1,
            format!(
                "review item {} has no threat-remediation capability",
                selection.item.id
            ),
        );
    };
    let action = match selection.mode {
        crate::cleaner::DeletionMode::Quarantine => {
            crate::protection::quarantine::QuarantineAction::Quarantine
        }
        crate::cleaner::DeletionMode::PermanentDelete => {
            crate::protection::quarantine::QuarantineAction::Delete
        }
        _ => {
            return failed_target_execution(
                TargetExecutionTerminal::CriticalFailure,
                1,
                format!(
                    "review item {} requested an invalid malware operation",
                    selection.item.id
                ),
            );
        }
    };
    let capability = match preview.confirm(action) {
        Ok(capability) => capability,
        Err(error) => {
            return failed_target_execution(
                TargetExecutionTerminal::CriticalFailure,
                1,
                error.to_string(),
            )
        }
    };
    let outcome = match (action, quarantine_home) {
        (crate::protection::quarantine::QuarantineAction::Quarantine, Some(home)) => {
            capability.execute_controlled_in_home(home, || cancel_token.is_cancelled())
        }
        (crate::protection::quarantine::QuarantineAction::Quarantine, None) => {
            return failed_target_execution(
                TargetExecutionTerminal::OrdinaryFailure,
                1,
                "local quarantine directory is unavailable".into(),
            );
        }
        _ => capability.execute_controlled(|| cancel_token.is_cancelled()),
    };
    let retained_recovery_path = outcome.retained_recovery_path;
    let requires_recovery = retained_recovery_path.is_some();
    let terminal = match outcome.terminal {
        crate::protection::quarantine::ThreatRemediationTerminal::Completed => {
            TargetExecutionTerminal::Completed
        }
        crate::protection::quarantine::ThreatRemediationTerminal::OrdinaryFailure => {
            TargetExecutionTerminal::OrdinaryFailure
        }
        crate::protection::quarantine::ThreatRemediationTerminal::CriticalFailure => {
            TargetExecutionTerminal::CriticalFailure
        }
        crate::protection::quarantine::ThreatRemediationTerminal::Cancelled { .. } => {
            TargetExecutionTerminal::Cancelled
        }
    };
    let failed = u64::from(matches!(
        outcome.terminal,
        crate::protection::quarantine::ThreatRemediationTerminal::OrdinaryFailure
            | crate::protection::quarantine::ThreatRemediationTerminal::CriticalFailure
            | crate::protection::quarantine::ThreatRemediationTerminal::Cancelled {
                target_started: true
            }
    ));
    TargetExecution {
        terminal,
        succeeded: outcome.completed_targets,
        failed,
        skipped: u64::from(matches!(
            outcome.terminal,
            crate::protection::quarantine::ThreatRemediationTerminal::Cancelled {
                target_started: false
            }
        )),
        logical_bytes_removed: outcome.logical_bytes_removed,
        bytes_ready_to_reclaim: 0,
        detail: outcome.result.error_message,
        retained_recovery_path,
        requires_recovery,
    }
}

fn classify_clean_error(error: &crate::cleaner::CleanError) -> TargetExecutionTerminal {
    match error {
        crate::cleaner::CleanError::Cancelled { .. } => TargetExecutionTerminal::Cancelled,
        crate::cleaner::CleanError::CleanupMode(_)
        | crate::cleaner::CleanError::IdentityMismatch { .. }
        | crate::cleaner::CleanError::ScopeIdentityMismatch { .. }
        | crate::cleaner::CleanError::ScopeViolation { .. }
        | crate::cleaner::CleanError::InvalidScope { .. }
        | crate::cleaner::CleanError::ProtectedPath { .. }
        | crate::cleaner::CleanError::SymlinkAttack { .. }
        | crate::cleaner::CleanError::UnsupportedTarget { .. }
        | crate::cleaner::CleanError::NotApproved { .. }
        | crate::cleaner::CleanError::OperationNotAllowed { .. }
        | crate::cleaner::CleanError::InvalidPlan { .. }
        | crate::cleaner::CleanError::DestinationConflict { .. }
        | crate::cleaner::CleanError::RecoveryRequired
        | crate::cleaner::CleanError::ShredDirectory { .. } => {
            TargetExecutionTerminal::CriticalFailure
        }
        _ => TargetExecutionTerminal::OrdinaryFailure,
    }
}

fn clean_error_detail(error: &crate::cleaner::CleanError) -> String {
    match error {
        crate::cleaner::CleanError::RecoveryRequired => {
            "cleanup recovery requires local follow-up".into()
        }
        _ => error.to_string(),
    }
}

fn failed_target_execution(
    terminal: TargetExecutionTerminal,
    planned: u64,
    detail: String,
) -> TargetExecution {
    let failed = u64::from(!matches!(terminal, TargetExecutionTerminal::Cancelled));
    TargetExecution {
        terminal,
        succeeded: 0,
        failed,
        skipped: planned.saturating_sub(failed),
        logical_bytes_removed: 0,
        bytes_ready_to_reclaim: 0,
        detail: Some(detail),
        retained_recovery_path: None,
        requires_recovery: false,
    }
}

fn record_smart_care_feature_activity(
    log: &crate::activity::ActivityLog,
    result: &SmartCareFeatureAccumulator,
) {
    let mode = (result.modes.len() == 1)
        .then(|| result.modes.iter().next().copied())
        .flatten();
    let event = crate::activity::ActivityEvent {
        timestamp: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs()),
        kind: activity_kind(result.feature),
        label: format!("Smart Care {:?}", result.feature),
        bytes_freed: result
            .logical_bytes_removed
            .saturating_add(result.bytes_ready_to_reclaim),
        logical_bytes_removed: result.logical_bytes_removed,
        // The run samples all affected volumes once. That aggregate cannot be
        // truthfully apportioned among feature events, so it remains on the
        // public run result instead of being duplicated here.
        available_capacity_delta: None,
        bytes_ready_to_reclaim: result.bytes_ready_to_reclaim,
        mode,
        items_removed: result.succeeded,
        local_details: result.local_details.clone(),
    };
    if let Err(error) = log.append(&event) {
        tracing::warn!("Failed to record Smart Care activity: {error}");
    }
}

fn activity_kind(feature: FfiFeature) -> crate::activity::ActivityKind {
    use crate::activity::ActivityKind;
    match feature {
        FfiFeature::SystemJunkClean => ActivityKind::SystemJunk,
        FfiFeature::EmptyTrash => ActivityKind::TrashEmpty,
        FfiFeature::BrowserPrivacyClean => ActivityKind::BrowserPrivacy,
        FfiFeature::MailAttachmentsClean => ActivityKind::MailAttachments,
        _ => ActivityKind::Other,
    }
}

fn invalid_selection(reason: &str) -> EmeraldError {
    EmeraldError::PermissionDenied {
        msg: format!("Smart Care selection is invalid: {reason}"),
    }
}

fn deletion_mode(mode: FfiDeletionMode) -> crate::cleaner::DeletionMode {
    match mode {
        FfiDeletionMode::PermanentDelete => crate::cleaner::DeletionMode::PermanentDelete,
        FfiDeletionMode::Trash => crate::cleaner::DeletionMode::Trash,
        FfiDeletionMode::SecureDelete => crate::cleaner::DeletionMode::SecureDelete,
        FfiDeletionMode::Quarantine => crate::cleaner::DeletionMode::Quarantine,
        FfiDeletionMode::PlatformManaged => crate::cleaner::DeletionMode::PlatformManaged,
        FfiDeletionMode::Transform => crate::cleaner::DeletionMode::Transform,
    }
}

fn execution_order(feature: FfiFeature) -> (u8, u8) {
    let group = match feature {
        FfiFeature::MalwareHandleThreat => 0,
        FfiFeature::BrowserPrivacyClean => 1,
        FfiFeature::SystemJunkClean => 2,
        FfiFeature::MailAttachmentsClean => 3,
        FfiFeature::EmptyTrash => 5,
        _ => 4,
    };
    (group, feature_tie_breaker(feature))
}

fn percentage(completed: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        (completed as f64 / total as f64) * 100.0
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex as StdMutex};
    use std::time::{Duration, Instant, SystemTime};

    use super::*;
    use crate::ffi::{FfiDeletionMode, FfiFeature};
    use crate::mail::{MailAttachment, MailAttachmentRecoverability, MailAttachmentSourceKind};
    use crate::models::protection::{
        ProtectionResult, ProtectionStatus, ThreatCategory, ThreatInfo, ThreatSeverity,
    };
    use crate::models::{FileInfo, JunkCategory, ScanResult};
    use crate::privacy::{Browser, BrowserData};
    use crate::scanner::downloads::{DownloadCategory, DownloadItem};
    use crate::scanner::similar_images::{SimilarImageGroup, SimilarImageInfo};
    use crate::scanner::LargeFile;
    use crate::smart_scan::{ApplicationsResult, MyClutterResult, SmartScanResult};
    use crate::speed::{
        OptimizationTask, RecommendationPriority, SpeedDiagnosis, SpeedRecommendation,
    };
    use crate::trash::{TrashBin, TrashEntry};

    const TTL: Duration = Duration::from_secs(15 * 60);

    fn session(captured_at: Instant) -> StoredSmartCareSession {
        StoredSmartCareSession::empty(captured_at)
    }

    pub(super) fn empty_detailed_scan() -> SmartScanResult {
        SmartScanResult {
            junk_files: ScanResult {
                junk_files: Vec::new(),
                disk_usage: Vec::new(),
                large_files: Vec::new(),
                duplicates: Vec::new(),
                scan_duration: Duration::ZERO,
                total_recoverable_space: 0,
            },
            mail_attachments: Vec::new(),
            trash_bins: Vec::new(),
            browser_data: Vec::new(),
            protection: ProtectionResult {
                threats: Vec::new(),
                files_scanned: 0,
                directories_scanned: 0,
                scan_duration: Duration::ZERO,
                status: ProtectionStatus::Clean,
                terminal: crate::models::protection::ScanTerminal::Completed,
                issue_reasons: Vec::new(),
            },
            speed_diagnosis: SpeedDiagnosis {
                recommendations: Vec::new(),
                overall_score: 100,
                memory_usage_percent: 0.0,
                disk_usage_percent: 0.0,
            },
            applications: ApplicationsResult {
                installed_apps: Vec::new(),
                outdated_apps: Vec::new(),
                unused_apps: Vec::new(),
                total_count: 0,
                total_size: 0,
                updatable_count: 0,
            },
            my_clutter: MyClutterResult {
                duplicate_groups: Vec::new(),
                duplicate_wasted: 0,
                large_files: Vec::new(),
                old_files: Vec::new(),
                similar_image_groups: Vec::new(),
                similar_images_wasted: 0,
                downloads_items: Vec::new(),
                downloads_size: 0,
                total_clutter_size: 0,
            },
            cloud_summary: None,
            total_recoverable: 0,
            scan_duration_ms: 1,
            warnings: Vec::new(),
        }
    }

    fn fixture_file(root: &std::path::Path, name: &str, bytes: &[u8]) -> PathBuf {
        let path = root.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&path, bytes).unwrap();
        std::fs::canonicalize(path).unwrap()
    }

    pub(super) fn junk(path: PathBuf, size: u64, safe: bool) -> FileInfo {
        FileInfo {
            path,
            size,
            category: JunkCategory::SystemJunk,
            modified: Some(SystemTime::UNIX_EPOCH),
            is_safe_to_delete: safe,
        }
    }

    fn mail(
        path: PathBuf,
        size: u64,
        recoverability: MailAttachmentRecoverability,
    ) -> MailAttachment {
        MailAttachment {
            path,
            size,
            subject: Some("Fixture message".into()),
            date: None,
            source_kind: MailAttachmentSourceKind::QuickLookDownload,
            recoverability,
        }
    }

    fn large(path: PathBuf, size: u64, age_days: u64) -> LargeFile {
        LargeFile {
            path,
            size,
            last_accessed: SystemTime::UNIX_EPOCH,
            last_modified: SystemTime::UNIX_EPOCH,
            age_days,
            hard_linked: false,
        }
    }

    fn image(path: PathBuf, size: u64, width: u32, height: u32) -> SimilarImageInfo {
        SimilarImageInfo {
            path,
            size,
            width,
            height,
            phash: "0123456789abcdef".into(),
            identity: None,
            content_digest: None,
        }
    }

    fn prepared(scan: &SmartScanResult, fixture_root: &Path) -> PreparedSmartCareScan {
        prepare_smart_care_scan_with_context(
            scan,
            Instant::now(),
            &SmartCareBuildContext::fixture(fixture_root, None),
        )
        .unwrap()
    }

    fn prepared_with_hook(
        scan: &SmartScanResult,
        fixture_root: &Path,
        hook: std::sync::Arc<dyn Fn() + Send + Sync>,
    ) -> PreparedSmartCareScan {
        prepare_smart_care_scan_with_context(
            scan,
            Instant::now(),
            &SmartCareBuildContext::fixture(fixture_root, Some(hook)),
        )
        .unwrap()
    }

    fn item_for_file<'a>(
        prepared: &'a PreparedSmartCareScan,
        file_name: &str,
    ) -> &'a FfiSmartCareReviewItem {
        prepared
            .review_items
            .iter()
            .find(|item| item.title == file_name)
            .unwrap_or_else(|| panic!("missing review item {file_name}"))
    }

    fn install_prepared(
        store: &SmartCareSessionStore,
        prepared: PreparedSmartCareScan,
    ) -> (String, Vec<FfiSmartCareReviewItem>) {
        let items = prepared.review_items.clone();
        let token = store.install(prepared.session).unwrap();
        (token, items)
    }

    fn selection(item: &FfiSmartCareReviewItem) -> crate::ffi::FfiSmartCareSelection {
        crate::ffi::FfiSmartCareSelection {
            item_id: item.id.clone(),
            mode: item.default_mode,
        }
    }

    fn run_fixture(
        store: &SmartCareSessionStore,
        request: crate::ffi::FfiSmartCareRunRequest,
        fixture_root: &Path,
        activity_log: &crate::activity::ActivityLog,
        cancel: &crate::ffi::CancellationToken,
    ) -> Result<crate::ffi::FfiSmartCareRunResult, EmeraldError> {
        let context = SmartCareRunContext::fixture(fixture_root, activity_log);
        run_smart_care_request_with_context(store, request, &context, cancel, |_| {})
    }

    #[test]
    fn run_rejects_item_from_another_session() {
        let temp = tempfile::tempdir().unwrap();
        let first = fixture_file(temp.path(), "first.cache", b"first");
        let second = fixture_file(temp.path(), "second.cache", b"second");
        let mut first_scan = empty_detailed_scan();
        first_scan
            .junk_files
            .junk_files
            .push(junk(first.clone(), 5, true));
        let mut second_scan = empty_detailed_scan();
        second_scan
            .junk_files
            .junk_files
            .push(junk(second.clone(), 6, true));
        let first_prepared = prepared(&first_scan, temp.path());
        let foreign_prepared = prepared(&second_scan, temp.path());
        let foreign_item = foreign_prepared.review_items[0].clone();
        let store = SmartCareSessionStore::default();
        let (token, _) = install_prepared(&store, first_prepared);
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));

        let result = run_fixture(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token: token.clone(),
                selections: vec![selection(&foreign_item)],
            },
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        );

        assert!(result.is_err());
        assert!(first.exists());
        assert!(second.exists());
        assert!(store.take_for_run(&token, TTL).is_err());
    }

    #[test]
    fn run_rejects_unallowed_mode_and_consumes_token() {
        let temp = tempfile::tempdir().unwrap();
        let path = fixture_file(temp.path(), "safe.cache", b"safe");
        let mut scan = empty_detailed_scan();
        scan.junk_files.junk_files.push(junk(path.clone(), 4, true));
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared(&scan, temp.path()));
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));

        let result = run_fixture(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token: token.clone(),
                selections: vec![crate::ffi::FfiSmartCareSelection {
                    item_id: items[0].id.clone(),
                    // System Junk deletes at once or uses the Trash; never secure deletion.
                    mode: FfiDeletionMode::SecureDelete,
                }],
            },
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        );

        assert!(result.is_err());
        assert!(path.exists());
        assert!(store.take_for_run(&token, TTL).is_err());
    }

    #[test]
    fn run_rejects_duplicate_group_when_keeper_would_be_deleted() {
        let temp = tempfile::tempdir().unwrap();
        let keeper = fixture_file(temp.path(), "a", b"same");
        let copy = fixture_file(temp.path(), "copy.bin", b"same");
        let mut scan = empty_detailed_scan();
        scan.my_clutter
            .duplicate_groups
            .push(vec![copy.clone(), keeper.clone()]);
        let mut prepared = prepared(&scan, temp.path());
        let stored_keeper = prepared
            .session
            .duplicate_group_keepers
            .values()
            .next()
            .unwrap();
        let keeper_id = stored_keeper.item_id.clone();
        let keeper_item = prepared.session.review_items.get_mut(&keeper_id).unwrap();
        keeper_item.allowed_modes = vec![FfiDeletionMode::PermanentDelete];
        let store = SmartCareSessionStore::default();
        let token = store.install(prepared.session).unwrap();
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));

        let result = run_fixture(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: vec![crate::ffi::FfiSmartCareSelection {
                    item_id: keeper_id,
                    mode: FfiDeletionMode::PermanentDelete,
                }],
            },
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        );

        assert!(result.is_err());
        assert!(keeper.exists());
        assert!(copy.exists());
    }

    #[test]
    fn run_executes_only_submitted_review_ids() {
        let temp = tempfile::tempdir().unwrap();
        let selected = fixture_file(temp.path(), "a.cache", b"aaaa");
        let omitted = fixture_file(temp.path(), "b.cache", b"bbbb");
        let mut scan = empty_detailed_scan();
        scan.junk_files.junk_files.extend([
            junk(selected.clone(), 4, true),
            junk(omitted.clone(), 4, true),
        ]);
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared(&scan, temp.path()));
        let selected_item = items.iter().find(|item| item.title == "a.cache").unwrap();
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));

        let result = run_fixture(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: vec![selection(selected_item)],
            },
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        )
        .unwrap();

        assert_eq!(result.status, crate::ffi::FfiSmartCareRunStatus::Succeeded);
        assert!(!selected.exists());
        assert!(omitted.exists());
        assert_eq!(result.logical_bytes_removed, 4);
        assert_eq!(result.bytes_ready_to_reclaim, 0);
    }

    #[test]
    fn run_cannot_replay_after_success_failure_or_cancel() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));

        let success = fixture_file(temp.path(), "success.cache", b"data");
        let mut scan = empty_detailed_scan();
        scan.junk_files
            .junk_files
            .push(junk(success.clone(), 4, true));
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared(&scan, temp.path()));
        let success_request = crate::ffi::FfiSmartCareRunRequest {
            token: token.clone(),
            selections: vec![selection(&items[0])],
        };
        let first = run_fixture(
            &store,
            success_request.clone(),
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(first.status, crate::ffi::FfiSmartCareRunStatus::Succeeded);
        assert!(run_fixture(
            &store,
            success_request,
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        )
        .is_err());

        let denied_parent = temp.path().join("denied");
        let failure = fixture_file(&denied_parent, "failure.cache", b"data");
        let mut scan = empty_detailed_scan();
        scan.junk_files
            .junk_files
            .push(junk(failure.clone(), 4, true));
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared(&scan, temp.path()));
        let failure_request = crate::ffi::FfiSmartCareRunRequest {
            token: token.clone(),
            selections: vec![selection(&items[0])],
        };
        std::fs::set_permissions(&denied_parent, std::fs::Permissions::from_mode(0o500)).unwrap();
        let first = run_fixture(
            &store,
            failure_request.clone(),
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        )
        .unwrap();
        std::fs::set_permissions(&denied_parent, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(first.status, crate::ffi::FfiSmartCareRunStatus::Failed);
        assert!(failure.exists());
        assert!(run_fixture(
            &store,
            failure_request,
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        )
        .is_err());

        let cancelled = fixture_file(temp.path(), "cancel.cache", b"data");
        let mut scan = empty_detailed_scan();
        scan.junk_files
            .junk_files
            .push(junk(cancelled.clone(), 4, true));
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared(&scan, temp.path()));
        let cancellation_request = crate::ffi::FfiSmartCareRunRequest {
            token: token.clone(),
            selections: vec![selection(&items[0])],
        };
        let cancel = crate::ffi::CancellationToken::new();
        cancel.cancel();
        let first = run_fixture(
            &store,
            cancellation_request.clone(),
            temp.path(),
            &log,
            &cancel,
        )
        .unwrap();
        assert_eq!(first.status, crate::ffi::FfiSmartCareRunStatus::Cancelled);
        assert!(cancelled.exists());
        assert!(run_fixture(&store, cancellation_request, temp.path(), &log, &cancel,).is_err());
    }

    #[test]
    fn pre_cancelled_run_counts_the_first_unstarted_target_as_skipped() {
        let temp = tempfile::tempdir().unwrap();
        let path = fixture_file(temp.path(), "cancelled.cache", b"data");
        let mut scan = empty_detailed_scan();
        scan.junk_files.junk_files.push(junk(path.clone(), 4, true));
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared(&scan, temp.path()));
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));
        let cancel = crate::ffi::CancellationToken::new();
        cancel.cancel();

        let result = run_fixture(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: vec![selection(&items[0])],
            },
            temp.path(),
            &log,
            &cancel,
        )
        .unwrap();

        assert_eq!(result.status, crate::ffi::FfiSmartCareRunStatus::Cancelled);
        assert_eq!(
            result.feature_results[0].status,
            crate::ffi::FfiSmartCareRunStatus::Cancelled
        );
        assert_eq!(result.feature_results[0].skipped, 1);
        assert!(path.exists());
    }

    #[test]
    fn empty_run_consumes_token_and_returns_skipped() {
        let temp = tempfile::tempdir().unwrap();
        let store = SmartCareSessionStore::default();
        let token = store.install(session(Instant::now())).unwrap();
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));

        let result = run_fixture(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token: token.clone(),
                selections: Vec::new(),
            },
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        )
        .unwrap();

        assert_eq!(result.status, crate::ffi::FfiSmartCareRunStatus::Skipped);
        assert!(result.feature_results.is_empty());
        assert!(store.take_for_run(&token, TTL).is_err());
    }

    #[test]
    fn scan_follow_up_only_run_reports_unresolved_follow_up() {
        let temp = tempfile::tempdir().unwrap();
        let browser_path = fixture_file(temp.path(), "Safari/Cookies", b"cookie");
        let mut scan = empty_detailed_scan();
        scan.browser_data.push(BrowserData {
            browser: Browser::Safari,
            data_paths: vec![browser_path],
            total_size: 6,
            is_installed: true,
            is_running: true,
        });
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared(&scan, temp.path()));
        assert!(items.is_empty());
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));

        let result = run_fixture(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: Vec::new(),
            },
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        )
        .unwrap();

        assert_eq!(
            result.status,
            crate::ffi::FfiSmartCareRunStatus::RequiresFollowUp
        );
        assert!(result.requires_follow_up);
        assert!(result.feature_results.is_empty());
    }

    #[test]
    fn run_preserves_new_trash_entries_not_captured_by_scan() {
        let temp = tempfile::tempdir().unwrap();
        let captured = fixture_file(temp.path(), "captured.txt", b"old");
        let mut scan = empty_detailed_scan();
        scan.trash_bins.push(TrashBin {
            path: temp.path().to_path_buf(),
            size: 3,
            file_count: 1,
            entries: vec![TrashEntry::capture(captured.clone(), 3).unwrap()],
        });
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared(&scan, temp.path()));
        let new_entry = fixture_file(temp.path(), "new-after-scan.txt", b"new");
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));

        let result = run_fixture(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: vec![selection(&items[0])],
            },
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        )
        .unwrap();

        assert_eq!(result.status, crate::ffi::FfiSmartCareRunStatus::Succeeded);
        assert!(!captured.exists());
        assert_eq!(std::fs::read(new_entry).unwrap(), b"new");
    }

    #[test]
    fn identity_mismatch_stops_scheduling_remaining_features() {
        let temp = tempfile::tempdir().unwrap();
        let junk_path = fixture_file(temp.path(), "a-junk.cache", b"junk");
        let mail_path = fixture_file(temp.path(), "z-mail.cache", b"mail");
        let mut scan = empty_detailed_scan();
        scan.junk_files
            .junk_files
            .push(junk(junk_path.clone(), 4, true));
        scan.mail_attachments.push(mail(
            mail_path.clone(),
            4,
            MailAttachmentRecoverability::RecoverableUnmodified,
        ));
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared(&scan, temp.path()));
        std::fs::rename(&junk_path, temp.path().join("captured-junk.cache")).unwrap();
        std::fs::write(&junk_path, b"swap").unwrap();
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));

        let result = run_fixture(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: items.iter().map(selection).collect(),
            },
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        )
        .unwrap();

        assert_ne!(result.status, crate::ffi::FfiSmartCareRunStatus::Succeeded);
        assert!(mail_path.exists());
        assert_eq!(result.feature_results[0].failed, 1);
    }

    #[test]
    fn ordinary_failure_is_partial_and_never_all_green() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let denied_parent = temp.path().join("a-denied");
        let ok_parent = temp.path().join("z-ok");
        let denied = fixture_file(&denied_parent, "denied.cache", b"deny");
        let ok = fixture_file(&ok_parent, "ok.cache", b"okay");
        let mut scan = empty_detailed_scan();
        scan.junk_files
            .junk_files
            .extend([junk(denied.clone(), 4, true), junk(ok.clone(), 4, true)]);
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared(&scan, temp.path()));
        std::fs::set_permissions(&denied_parent, std::fs::Permissions::from_mode(0o500)).unwrap();
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));

        let result = run_fixture(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: items.iter().map(selection).collect(),
            },
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        )
        .unwrap();
        std::fs::set_permissions(&denied_parent, std::fs::Permissions::from_mode(0o700)).unwrap();

        assert_eq!(
            result.status,
            crate::ffi::FfiSmartCareRunStatus::PartialFailure
        );
        assert!(denied.exists());
        assert!(!ok.exists());
        assert_eq!(result.feature_results[0].failed, 1);
        assert_eq!(result.feature_results[0].succeeded, 1);
    }

    #[test]
    fn malware_ordinary_failure_continues_to_later_features() {
        let temp = tempfile::tempdir().unwrap();
        let threat = fixture_file(temp.path(), "threat.bin", b"bad");
        let junk_path = fixture_file(temp.path(), "later.cache", b"junk");
        let invalid_home = fixture_file(temp.path(), "not-a-home", b"file");
        let mut scan = empty_detailed_scan();
        scan.protection.threats.push(ThreatInfo {
            path: threat.clone(),
            threat_name: "Fixture.Threat".into(),
            severity: ThreatSeverity::High,
            category: ThreatCategory::Malware,
            description: "fixture".into(),
            matched_rule: "fixture-rule".into(),
        });
        scan.junk_files
            .junk_files
            .push(junk(junk_path.clone(), 4, true));
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared(&scan, temp.path()));
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));
        let context = SmartCareRunContext {
            activity_log: &log,
            quarantine_home: Some(invalid_home),
            fixture_trash: None,
        };

        let result = run_smart_care_request_with_context(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: items.iter().map(selection).collect(),
            },
            &context,
            &crate::ffi::CancellationToken::new(),
            |_| {},
        )
        .unwrap();

        assert_eq!(
            result.status,
            crate::ffi::FfiSmartCareRunStatus::PartialFailure
        );
        assert!(threat.exists());
        assert!(!junk_path.exists());
        assert_eq!(
            result
                .feature_results
                .iter()
                .find(|feature| feature.feature == FfiFeature::MalwareHandleThreat)
                .unwrap()
                .failed,
            1
        );
    }

    #[test]
    fn malware_identity_mismatch_stops_later_features() {
        let temp = tempfile::tempdir().unwrap();
        let threat = fixture_file(temp.path(), "threat.bin", b"captured");
        let junk_path = fixture_file(temp.path(), "later.cache", b"junk");
        let mut scan = empty_detailed_scan();
        scan.protection.threats.push(ThreatInfo {
            path: threat.clone(),
            threat_name: "Fixture.Threat".into(),
            severity: ThreatSeverity::High,
            category: ThreatCategory::Malware,
            description: "fixture".into(),
            matched_rule: "fixture-rule".into(),
        });
        scan.junk_files
            .junk_files
            .push(junk(junk_path.clone(), 4, true));
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared(&scan, temp.path()));
        std::fs::rename(&threat, temp.path().join("captured.bin")).unwrap();
        std::fs::write(&threat, b"replacement").unwrap();
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));

        let result = run_fixture(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: items.iter().map(selection).collect(),
            },
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        )
        .unwrap();

        assert_eq!(
            result.status,
            crate::ffi::FfiSmartCareRunStatus::Failed,
            "{result:?}; activity={:?}",
            log.all()
        );
        assert!(junk_path.exists());
        assert_eq!(
            result
                .feature_results
                .iter()
                .find(|feature| feature.feature == FfiFeature::SystemJunkClean)
                .unwrap()
                .skipped,
            1
        );
    }

    #[test]
    fn late_malware_tree_change_stops_later_features() {
        let temp = tempfile::tempdir().unwrap();
        let threat = temp.path().join("Threat.app");
        std::fs::create_dir(&threat).unwrap();
        std::fs::write(threat.join("payload"), b"captured").unwrap();
        let threat = threat.canonicalize().unwrap();
        let junk_path = fixture_file(temp.path(), "later.cache", b"junk");
        let mut scan = empty_detailed_scan();
        scan.protection.threats.push(ThreatInfo {
            path: threat.clone(),
            threat_name: "Fixture.Threat".into(),
            severity: ThreatSeverity::High,
            category: ThreatCategory::Malware,
            description: "fixture".into(),
            matched_rule: "fixture-rule".into(),
        });
        scan.junk_files
            .junk_files
            .push(junk(junk_path.clone(), 4, true));
        let mut prepared = prepared(&scan, temp.path());
        let threat_id = prepared
            .review_items
            .iter()
            .find(|item| item.feature == FfiFeature::MalwareHandleThreat)
            .unwrap()
            .id
            .clone();
        let changed = threat.clone();
        let StoredSmartCareSpecializedCapability::ThreatRemediation(preview) = prepared
            .session
            .specialized_action_capabilities
            .get_mut(&threat_id)
            .unwrap();
        preview.set_test_control(
            crate::protection::quarantine::ThreatRemediationTestControl::cross_volume(
                Arc::new(move || {
                    std::fs::write(changed.join("late-replacement"), b"changed").unwrap();
                }),
                Arc::new(|| false),
            ),
        );
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared);
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));

        let result = run_fixture(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: items.iter().map(selection).collect(),
            },
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        )
        .unwrap();

        assert_eq!(result.status, crate::ffi::FfiSmartCareRunStatus::Failed);
        assert!(junk_path.exists());
        assert_eq!(
            result
                .feature_results
                .iter()
                .find(|feature| feature.feature == FfiFeature::SystemJunkClean)
                .unwrap()
                .skipped,
            1
        );
    }

    #[test]
    fn child_not_found_with_unchanged_malware_root_remains_ordinary() {
        let temp = tempfile::tempdir().unwrap();
        let threat = temp.path().join("Threat.app");
        std::fs::create_dir(&threat).unwrap();
        std::fs::write(threat.join("payload"), b"captured").unwrap();
        let threat = threat.canonicalize().unwrap();
        let junk_path = fixture_file(temp.path(), "later.cache", b"junk");
        let mut scan = empty_detailed_scan();
        scan.protection.threats.push(ThreatInfo {
            path: threat.clone(),
            threat_name: "Fixture.Threat".into(),
            severity: ThreatSeverity::High,
            category: ThreatCategory::Malware,
            description: "fixture".into(),
            matched_rule: "fixture-rule".into(),
        });
        scan.junk_files
            .junk_files
            .push(junk(junk_path.clone(), 4, true));
        let mut prepared = prepared(&scan, temp.path());
        let threat_id = prepared
            .review_items
            .iter()
            .find(|item| item.feature == FfiFeature::MalwareHandleThreat)
            .unwrap()
            .id
            .clone();
        let changed = threat.clone();
        let StoredSmartCareSpecializedCapability::ThreatRemediation(preview) = prepared
            .session
            .specialized_action_capabilities
            .get_mut(&threat_id)
            .unwrap();
        preview.set_test_control(
            crate::protection::quarantine::ThreatRemediationTestControl::cross_volume(
                Arc::new(move || {
                    let child = changed.join("payload");
                    crate::protection::quarantine::install_source_tree_identity_confirmation_test_hook(
                        Arc::new(move |relative| {
                            if relative == Path::new("payload") {
                                std::fs::remove_file(&child).unwrap();
                            }
                        }),
                        Arc::new(|| {}),
                    );
                }),
                Arc::new(|| false),
            ),
        );
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared);
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));

        let result = run_fixture(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: items.iter().map(selection).collect(),
            },
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        )
        .unwrap();

        assert_eq!(
            result.status,
            crate::ffi::FfiSmartCareRunStatus::PartialFailure
        );
        assert!(threat.exists());
        assert!(!junk_path.exists());
    }

    #[test]
    fn child_not_found_then_malware_root_replacement_stops_later_features() {
        let temp = tempfile::tempdir().unwrap();
        let threat = temp.path().join("Threat.app");
        let displaced = temp.path().join("captured-Threat.app");
        std::fs::create_dir(&threat).unwrap();
        std::fs::write(threat.join("payload"), b"captured").unwrap();
        let threat = threat.canonicalize().unwrap();
        let junk_path = fixture_file(temp.path(), "later.cache", b"junk");
        let mut scan = empty_detailed_scan();
        scan.protection.threats.push(ThreatInfo {
            path: threat.clone(),
            threat_name: "Fixture.Threat".into(),
            severity: ThreatSeverity::High,
            category: ThreatCategory::Malware,
            description: "fixture".into(),
            matched_rule: "fixture-rule".into(),
        });
        scan.junk_files
            .junk_files
            .push(junk(junk_path.clone(), 4, true));
        let mut prepared = prepared(&scan, temp.path());
        let threat_id = prepared
            .review_items
            .iter()
            .find(|item| item.feature == FfiFeature::MalwareHandleThreat)
            .unwrap()
            .id
            .clone();
        let changed = threat.clone();
        let displaced_for_hook = displaced.clone();
        let StoredSmartCareSpecializedCapability::ThreatRemediation(preview) = prepared
            .session
            .specialized_action_capabilities
            .get_mut(&threat_id)
            .unwrap();
        preview.set_test_control(
            crate::protection::quarantine::ThreatRemediationTestControl::cross_volume(
                Arc::new(move || {
                    let child = changed.join("payload");
                    let root = changed.clone();
                    let displaced = displaced_for_hook.clone();
                    crate::protection::quarantine::install_source_tree_identity_confirmation_test_hook(
                        Arc::new(move |relative| {
                            if relative == Path::new("payload") {
                                std::fs::remove_file(&child).unwrap();
                            }
                        }),
                        Arc::new(move || {
                            std::fs::rename(&root, &displaced).unwrap();
                            std::fs::create_dir(&root).unwrap();
                            std::fs::write(root.join("payload"), b"replaced").unwrap();
                        }),
                    );
                }),
                Arc::new(|| false),
            ),
        );
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared);
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));

        let result = run_fixture(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: items.iter().map(selection).collect(),
            },
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        )
        .unwrap();

        assert_eq!(result.status, crate::ffi::FfiSmartCareRunStatus::Failed);
        assert_eq!(std::fs::read(threat.join("payload")).unwrap(), b"replaced");
        assert!(displaced.exists());
        assert!(junk_path.exists());
        assert_eq!(
            result
                .feature_results
                .iter()
                .find(|feature| feature.feature == FfiFeature::SystemJunkClean)
                .unwrap()
                .skipped,
            1
        );
    }

    fn assert_late_malware_root_loss_stops_later_features(remove_root: bool) {
        let temp = tempfile::tempdir().unwrap();
        let threat = temp.path().join("Threat.app");
        let displaced = temp.path().join("renamed-Threat.app");
        std::fs::create_dir(&threat).unwrap();
        std::fs::write(threat.join("payload"), b"captured").unwrap();
        let threat = threat.canonicalize().unwrap();
        let junk_path = fixture_file(temp.path(), "later.cache", b"junk");
        let mut scan = empty_detailed_scan();
        scan.protection.threats.push(ThreatInfo {
            path: threat.clone(),
            threat_name: "Fixture.Threat".into(),
            severity: ThreatSeverity::High,
            category: ThreatCategory::Malware,
            description: "fixture".into(),
            matched_rule: "fixture-rule".into(),
        });
        scan.junk_files
            .junk_files
            .push(junk(junk_path.clone(), 4, true));
        let mut prepared = prepared(&scan, temp.path());
        let threat_id = prepared
            .review_items
            .iter()
            .find(|item| item.feature == FfiFeature::MalwareHandleThreat)
            .unwrap()
            .id
            .clone();
        let changed = threat.clone();
        let StoredSmartCareSpecializedCapability::ThreatRemediation(preview) = prepared
            .session
            .specialized_action_capabilities
            .get_mut(&threat_id)
            .unwrap();
        preview.set_test_control(
            crate::protection::quarantine::ThreatRemediationTestControl::cross_volume(
                Arc::new(move || {
                    if remove_root {
                        std::fs::remove_dir_all(&changed).unwrap();
                    } else {
                        std::fs::rename(&changed, &displaced).unwrap();
                    }
                }),
                Arc::new(|| false),
            ),
        );
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared);
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));

        let result = run_fixture(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: items.iter().map(selection).collect(),
            },
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        )
        .unwrap();

        assert_eq!(result.status, crate::ffi::FfiSmartCareRunStatus::Failed);
        assert!(junk_path.exists());
        assert_eq!(
            result
                .feature_results
                .iter()
                .find(|feature| feature.feature == FfiFeature::SystemJunkClean)
                .unwrap()
                .skipped,
            1
        );
    }

    #[test]
    fn recursive_copy_child_not_found_with_unchanged_malware_root_remains_ordinary() {
        let temp = tempfile::tempdir().unwrap();
        let threat = temp.path().join("Threat.app");
        std::fs::create_dir(&threat).unwrap();
        std::fs::write(threat.join("payload"), b"captured").unwrap();
        let threat = threat.canonicalize().unwrap();
        let junk_path = fixture_file(temp.path(), "later.cache", b"junk");
        let mut scan = empty_detailed_scan();
        scan.protection.threats.push(ThreatInfo {
            path: threat.clone(),
            threat_name: "Fixture.Threat".into(),
            severity: ThreatSeverity::High,
            category: ThreatCategory::Malware,
            description: "fixture".into(),
            matched_rule: "fixture-rule".into(),
        });
        scan.junk_files
            .junk_files
            .push(junk(junk_path.clone(), 4, true));
        let mut prepared = prepared(&scan, temp.path());
        let threat_id = prepared
            .review_items
            .iter()
            .find(|item| item.feature == FfiFeature::MalwareHandleThreat)
            .unwrap()
            .id
            .clone();
        let StoredSmartCareSpecializedCapability::ThreatRemediation(preview) = prepared
            .session
            .specialized_action_capabilities
            .get_mut(&threat_id)
            .unwrap();
        preview.set_test_control(
            crate::protection::quarantine::ThreatRemediationTestControl::cross_volume(
                Arc::new(|| {}),
                Arc::new(|| false),
            ),
        );
        let child = threat.join("payload");
        crate::cleaner::install_recursive_copy_source_test_hook(Arc::new(
            move |point, relative| {
                if point != crate::cleaner::RecursiveCopySourceTestPoint::ChildStat {
                    return false;
                }
                assert_eq!(relative, Path::new("payload"));
                std::fs::remove_file(&child).unwrap();
                true
            },
        ));
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared);
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));

        let result = run_fixture(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: items.iter().map(selection).collect(),
            },
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        )
        .unwrap();

        assert_eq!(
            result.status,
            crate::ffi::FfiSmartCareRunStatus::PartialFailure
        );
        assert!(threat.exists());
        assert!(!junk_path.exists());
    }

    #[test]
    fn recursive_copy_child_not_found_then_root_replacement_stops_later_features() {
        let temp = tempfile::tempdir().unwrap();
        let threat = temp.path().join("Threat.app");
        let displaced = temp.path().join("captured-Threat.app");
        std::fs::create_dir(&threat).unwrap();
        std::fs::write(threat.join("payload"), b"captured").unwrap();
        let threat = threat.canonicalize().unwrap();
        let junk_path = fixture_file(temp.path(), "later.cache", b"junk");
        let mut scan = empty_detailed_scan();
        scan.protection.threats.push(ThreatInfo {
            path: threat.clone(),
            threat_name: "Fixture.Threat".into(),
            severity: ThreatSeverity::High,
            category: ThreatCategory::Malware,
            description: "fixture".into(),
            matched_rule: "fixture-rule".into(),
        });
        scan.junk_files
            .junk_files
            .push(junk(junk_path.clone(), 4, true));
        let mut prepared = prepared(&scan, temp.path());
        let threat_id = prepared
            .review_items
            .iter()
            .find(|item| item.feature == FfiFeature::MalwareHandleThreat)
            .unwrap()
            .id
            .clone();
        let StoredSmartCareSpecializedCapability::ThreatRemediation(preview) = prepared
            .session
            .specialized_action_capabilities
            .get_mut(&threat_id)
            .unwrap();
        preview.set_test_control(
            crate::protection::quarantine::ThreatRemediationTestControl::cross_volume(
                Arc::new(|| {}),
                Arc::new(|| false),
            ),
        );
        let changed = threat.clone();
        let displaced_for_hook = displaced.clone();
        crate::cleaner::install_recursive_copy_source_test_hook(Arc::new(
            move |point, relative| {
                if point != crate::cleaner::RecursiveCopySourceTestPoint::ChildStat {
                    return false;
                }
                assert_eq!(relative, Path::new("payload"));
                std::fs::remove_file(changed.join("payload")).unwrap();
                std::fs::rename(&changed, &displaced_for_hook).unwrap();
                std::fs::create_dir(&changed).unwrap();
                std::fs::write(changed.join("payload"), b"replaced").unwrap();
                true
            },
        ));
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared);
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));

        let result = run_fixture(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: items.iter().map(selection).collect(),
            },
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        )
        .unwrap();

        assert_eq!(result.status, crate::ffi::FfiSmartCareRunStatus::Failed);
        assert_eq!(std::fs::read(threat.join("payload")).unwrap(), b"replaced");
        assert!(displaced.exists());
        assert!(junk_path.exists());
        assert_eq!(
            result
                .feature_results
                .iter()
                .find(|feature| feature.feature == FfiFeature::SystemJunkClean)
                .unwrap()
                .skipped,
            1
        );
    }

    #[cfg(unix)]
    #[test]
    fn recursive_copy_source_root_symlink_substitution_stops_later_features() {
        // Catches removal of source-phase ELOOP classification: a reviewed
        // source replaced by a symlink must stop Smart Care scheduling.
        let temp = tempfile::tempdir().unwrap();
        let threat = temp.path().join("Threat.app");
        let displaced = temp.path().join("captured-Threat.app");
        let link_target = temp.path().join("link-target");
        std::fs::create_dir(&threat).unwrap();
        std::fs::write(threat.join("payload"), b"captured").unwrap();
        std::fs::create_dir(&link_target).unwrap();
        std::fs::write(link_target.join("sentinel"), b"must remain untouched").unwrap();
        let threat = threat.canonicalize().unwrap();
        let junk_path = fixture_file(temp.path(), "later.cache", b"junk");
        let mut scan = empty_detailed_scan();
        scan.protection.threats.push(ThreatInfo {
            path: threat.clone(),
            threat_name: "Fixture.Threat".into(),
            severity: ThreatSeverity::High,
            category: ThreatCategory::Malware,
            description: "fixture".into(),
            matched_rule: "fixture-rule".into(),
        });
        scan.junk_files
            .junk_files
            .push(junk(junk_path.clone(), 4, true));
        let mut prepared = prepared(&scan, temp.path());
        let threat_id = prepared
            .review_items
            .iter()
            .find(|item| item.feature == FfiFeature::MalwareHandleThreat)
            .unwrap()
            .id
            .clone();
        let StoredSmartCareSpecializedCapability::ThreatRemediation(preview) = prepared
            .session
            .specialized_action_capabilities
            .get_mut(&threat_id)
            .unwrap();
        preview.set_test_control(
            crate::protection::quarantine::ThreatRemediationTestControl::cross_volume(
                Arc::new(|| {}),
                Arc::new(|| false),
            ),
        );
        let changed = threat.clone();
        let displaced_for_hook = displaced.clone();
        let target_for_hook = link_target.clone();
        crate::cleaner::install_recursive_copy_source_test_hook(Arc::new(
            move |point, relative| {
                if point != crate::cleaner::RecursiveCopySourceTestPoint::RootOpen {
                    return false;
                }
                assert!(relative.as_os_str().is_empty());
                std::fs::rename(&changed, &displaced_for_hook).unwrap();
                std::os::unix::fs::symlink(&target_for_hook, &changed).unwrap();
                true
            },
        ));
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared);
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));

        let result = run_fixture(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: items.iter().map(selection).collect(),
            },
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        )
        .unwrap();

        assert_eq!(result.status, crate::ffi::FfiSmartCareRunStatus::Failed);
        assert!(std::fs::symlink_metadata(&threat)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            std::fs::read(link_target.join("sentinel")).unwrap(),
            b"must remain untouched"
        );
        assert_eq!(
            std::fs::read(displaced.join("payload")).unwrap(),
            b"captured"
        );
        assert!(junk_path.exists());
        assert_eq!(
            result
                .feature_results
                .iter()
                .find(|feature| feature.feature == FfiFeature::SystemJunkClean)
                .unwrap()
                .skipped,
            1
        );
    }

    #[cfg(unix)]
    #[test]
    fn recursive_copy_source_child_symlink_substitution_stops_later_features() {
        // Catches narrowing source-phase ELOOP handling to the root open:
        // a child replaced after stat must be equally critical and unfollowed.
        let temp = tempfile::tempdir().unwrap();
        let threat = temp.path().join("Threat.app");
        let displaced_child = temp.path().join("captured-payload");
        let link_target = temp.path().join("link-target");
        std::fs::create_dir(&threat).unwrap();
        std::fs::write(threat.join("payload"), b"captured").unwrap();
        std::fs::write(&link_target, b"must remain untouched").unwrap();
        let threat = threat.canonicalize().unwrap();
        let junk_path = fixture_file(temp.path(), "later.cache", b"junk");
        let mut scan = empty_detailed_scan();
        scan.protection.threats.push(ThreatInfo {
            path: threat.clone(),
            threat_name: "Fixture.Threat".into(),
            severity: ThreatSeverity::High,
            category: ThreatCategory::Malware,
            description: "fixture".into(),
            matched_rule: "fixture-rule".into(),
        });
        scan.junk_files
            .junk_files
            .push(junk(junk_path.clone(), 4, true));
        let mut prepared = prepared(&scan, temp.path());
        let threat_id = prepared
            .review_items
            .iter()
            .find(|item| item.feature == FfiFeature::MalwareHandleThreat)
            .unwrap()
            .id
            .clone();
        let StoredSmartCareSpecializedCapability::ThreatRemediation(preview) = prepared
            .session
            .specialized_action_capabilities
            .get_mut(&threat_id)
            .unwrap();
        preview.set_test_control(
            crate::protection::quarantine::ThreatRemediationTestControl::cross_volume(
                Arc::new(|| {}),
                Arc::new(|| false),
            ),
        );
        let changed_child = threat.join("payload");
        let displaced_for_hook = displaced_child.clone();
        let target_for_hook = link_target.clone();
        crate::cleaner::install_recursive_copy_source_test_hook(Arc::new(
            move |point, relative| {
                if point != crate::cleaner::RecursiveCopySourceTestPoint::ChildOpen {
                    return false;
                }
                assert_eq!(relative, Path::new("payload"));
                std::fs::rename(&changed_child, &displaced_for_hook).unwrap();
                std::os::unix::fs::symlink(&target_for_hook, &changed_child).unwrap();
                true
            },
        ));
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared);
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));

        let result = run_fixture(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: items.iter().map(selection).collect(),
            },
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        )
        .unwrap();

        assert_eq!(result.status, crate::ffi::FfiSmartCareRunStatus::Failed);
        assert!(std::fs::symlink_metadata(threat.join("payload"))
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            std::fs::read(&link_target).unwrap(),
            b"must remain untouched"
        );
        assert_eq!(std::fs::read(&displaced_child).unwrap(), b"captured");
        assert!(junk_path.exists());
        assert_eq!(
            result
                .feature_results
                .iter()
                .find(|feature| feature.feature == FfiFeature::SystemJunkClean)
                .unwrap()
                .skipped,
            1
        );
    }

    #[test]
    fn late_malware_root_rename_stops_later_features() {
        assert_late_malware_root_loss_stops_later_features(false);
    }

    #[test]
    fn late_malware_root_removal_stops_later_features() {
        assert_late_malware_root_loss_stops_later_features(true);
    }

    #[test]
    fn wrong_malware_removal_plan_stops_later_features() {
        let temp = tempfile::tempdir().unwrap();
        let threat = fixture_file(temp.path(), "threat.bin", b"captured");
        let junk_path = fixture_file(temp.path(), "later.cache", b"junk");
        let mut scan = empty_detailed_scan();
        scan.protection.threats.push(ThreatInfo {
            path: threat.clone(),
            threat_name: "Fixture.Threat".into(),
            severity: ThreatSeverity::High,
            category: ThreatCategory::Malware,
            description: "fixture".into(),
            matched_rule: "fixture-rule".into(),
        });
        scan.junk_files
            .junk_files
            .push(junk(junk_path.clone(), 4, true));
        let mut prepared = prepared(&scan, temp.path());
        let threat_id = prepared
            .review_items
            .iter()
            .find(|item| item.feature == FfiFeature::MalwareHandleThreat)
            .unwrap()
            .id
            .clone();
        let authority = crate::cleaner::MutationAuthority::new();
        let wrong_preview = authority
            .capture_preview(
                &[crate::cleaner::MutationCandidate::new(threat.clone(), 8)],
                &[crate::cleaner::MutationOperation::Trash],
                crate::cleaner::MutationScope::confined_to(temp.path()).unwrap(),
            )
            .unwrap();
        let wrong_plan = authority
            .approve_preview(
                &wrong_preview,
                std::slice::from_ref(&threat),
                crate::cleaner::MutationOperation::Trash,
            )
            .unwrap();
        let StoredSmartCareSpecializedCapability::ThreatRemediation(preview) = prepared
            .session
            .specialized_action_capabilities
            .get_mut(&threat_id)
            .unwrap();
        preview.replace_plan_for_test(wrong_plan);
        preview.set_test_control(
            crate::protection::quarantine::ThreatRemediationTestControl::cross_volume(
                Arc::new(|| {}),
                Arc::new(|| false),
            ),
        );
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared);
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));

        let result = run_fixture(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: items.iter().map(selection).collect(),
            },
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        )
        .unwrap();

        assert_eq!(result.status, crate::ffi::FfiSmartCareRunStatus::Failed);
        assert!(threat.exists());
        assert!(junk_path.exists());
        assert_eq!(
            result
                .feature_results
                .iter()
                .find(|feature| feature.feature == FfiFeature::SystemJunkClean)
                .unwrap()
                .skipped,
            1
        );
    }

    #[test]
    fn retained_quarantine_recovery_is_local_follow_up_and_token_stays_consumed() {
        let temp = tempfile::tempdir().unwrap();
        let threat = temp.path().join("Threat.app");
        std::fs::create_dir(&threat).unwrap();
        for index in 0..160 {
            std::fs::write(
                threat.join(format!("payload-{index:03}")),
                vec![index as u8; 16],
            )
            .unwrap();
        }
        let threat = threat.canonicalize().unwrap();
        let mut scan = empty_detailed_scan();
        scan.protection.threats.push(ThreatInfo {
            path: threat.clone(),
            threat_name: "Fixture.Threat".into(),
            severity: ThreatSeverity::High,
            category: ThreatCategory::Malware,
            description: "fixture".into(),
            matched_rule: "fixture-rule".into(),
        });
        let mut prepared = prepared(&scan, temp.path());
        let item = prepared.review_items[0].clone();
        let StoredSmartCareSpecializedCapability::ThreatRemediation(preview) = prepared
            .session
            .specialized_action_capabilities
            .get_mut(&item.id)
            .unwrap();
        preview.set_test_control(
            crate::protection::quarantine::ThreatRemediationTestControl::cross_volume(
                Arc::new(|| {}),
                Arc::new(|| false),
            ),
        );
        crate::cleaner::install_staged_delete_hook(
            crate::cleaner::StagedDeleteTestPoint::BeforeRootUnlink,
            {
                let root = temp.path().to_path_buf();
                move || {
                    let stage = std::fs::read_dir(&root)
                        .unwrap()
                        .filter_map(Result::ok)
                        .map(|entry| entry.path())
                        .find(|path| {
                            path.file_name().is_some_and(|name| {
                                name.to_string_lossy().starts_with(".emerald-stage-")
                            })
                        })
                        .expect("private deletion stage");
                    let staged = stage.join("Threat.app");
                    let displaced = stage.join("replacement");
                    std::fs::rename(&staged, displaced).unwrap();
                    std::fs::create_dir(&staged).unwrap();
                }
            },
        );
        let store = SmartCareSessionStore::default();
        let (token, _) = install_prepared(&store, prepared);
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));
        let progress = Arc::new(StdMutex::new(Vec::new()));
        let received = Arc::clone(&progress);

        let result = run_smart_care_request_with_context(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token: token.clone(),
                selections: vec![selection(&item)],
            },
            &SmartCareRunContext::fixture(temp.path(), &log),
            &crate::ffi::CancellationToken::new(),
            move |update| received.lock().unwrap().push(update),
        )
        .unwrap();

        assert_eq!(result.status, crate::ffi::FfiSmartCareRunStatus::Failed);
        assert!(result.requires_follow_up);
        let quarantine_dir = temp.path().join(".emerald/quarantine");
        let retained = std::fs::read_dir(&quarantine_dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.extension().and_then(|value| value.to_str()) != Some("json"))
            .expect("complete retained recovery copy");
        for index in 0..160 {
            assert_eq!(
                std::fs::read(retained.join(format!("payload-{index:03}"))).unwrap(),
                vec![index as u8; 16]
            );
        }
        let public = format!("{result:?}{:?}", progress.lock().unwrap());
        assert!(!public.contains(temp.path().to_string_lossy().as_ref()));
        assert!(result
            .feature_results
            .iter()
            .flat_map(|feature| &feature.public_errors)
            .all(|error| !error.contains(temp.path().to_string_lossy().as_ref())));
        let events = log.all();
        assert_eq!(events.len(), 1);
        assert!(events[0].local_details.iter().any(|detail| {
            detail.contains("retained cleanup recovery artifact")
                && detail.contains(retained.to_string_lossy().as_ref())
        }));
        let public_event = crate::ffi::FfiActivityEvent::from(events[0].clone());
        assert!(!format!("{public_event:?}").contains(retained.to_string_lossy().as_ref()));
        assert!(run_fixture(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: vec![selection(&item)],
            },
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        )
        .is_err());
    }

    #[test]
    fn public_result_redacts_paths_but_activity_log_keeps_local_detail() {
        let temp = tempfile::tempdir().unwrap();
        let path = fixture_file(temp.path(), "private-name.cache", b"same");
        let mut scan = empty_detailed_scan();
        scan.junk_files.junk_files.push(junk(path.clone(), 4, true));
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared(&scan, temp.path()));
        std::fs::rename(&path, temp.path().join("captured.cache")).unwrap();
        std::fs::write(&path, b"swap").unwrap();
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));

        let result = run_fixture(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: vec![selection(&items[0])],
            },
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        )
        .unwrap();

        let public = format!("{result:?}");
        assert!(!public.contains(temp.path().to_string_lossy().as_ref()));
        assert!(!public.contains("private-name.cache"));
        let events = log.all();
        assert_eq!(events.len(), 1);
        assert!(events[0]
            .local_details
            .iter()
            .any(|detail| detail.contains(path.to_string_lossy().as_ref())));
    }

    #[test]
    fn capacity_delta_never_relabels_trash_bytes_as_reclaimed() {
        let temp = tempfile::tempdir().unwrap();
        let captured = fixture_file(temp.path(), "captured-trash.txt", b"data");
        let mut scan = empty_detailed_scan();
        scan.trash_bins.push(TrashBin {
            path: temp.path().to_path_buf(),
            size: 4,
            file_count: 1,
            entries: vec![TrashEntry::capture(captured, 4).unwrap()],
        });
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared(&scan, temp.path()));
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));

        let result = run_fixture(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: vec![selection(&items[0])],
            },
            temp.path(),
            &log,
            &crate::ffi::CancellationToken::new(),
        )
        .unwrap();

        assert_eq!(result.logical_bytes_removed, 4);
        assert_eq!(result.bytes_ready_to_reclaim, 0);
        assert_eq!(result.feature_results[0].bytes_ready_to_reclaim, 0);
    }

    #[test]
    fn successful_trash_move_requires_follow_up_and_exact_empty_trash_stays_snapshot_bound() {
        let temp = tempfile::tempdir().unwrap();
        let fixture_trash = temp.path().join("fixture-trash");
        std::fs::create_dir(&fixture_trash).unwrap();
        let download = fixture_file(temp.path(), "Downloads/reviewed.dmg", b"move");
        let captured = fixture_file(&fixture_trash, "captured.txt", b"old");
        let mut scan = empty_detailed_scan();
        scan.my_clutter.downloads_items.push(DownloadItem {
            path: download.clone(),
            size: 4,
            category: DownloadCategory::Installer,
            last_modified: None,
            age_days: 30,
            reason: "Installer disk image".into(),
        });
        scan.trash_bins.push(TrashBin {
            path: fixture_trash.clone(),
            size: 3,
            file_count: 1,
            entries: vec![TrashEntry::capture(captured.clone(), 3).unwrap()],
        });
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared(&scan, temp.path()));
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));
        let context = SmartCareRunContext::fixture_with_trash(temp.path(), &fixture_trash, &log);

        let result = run_smart_care_request_with_context(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: items
                    .iter()
                    .map(|item| crate::ffi::FfiSmartCareSelection {
                        item_id: item.id.clone(),
                        mode: if item.feature == FfiFeature::DownloadsClean {
                            FfiDeletionMode::Trash
                        } else {
                            item.default_mode
                        },
                    })
                    .collect(),
            },
            &context,
            &crate::ffi::CancellationToken::new(),
            |_| {},
        )
        .unwrap();

        assert_eq!(result.status, crate::ffi::FfiSmartCareRunStatus::Succeeded);
        assert!(result.requires_follow_up);
        assert!(!download.exists());
        assert_eq!(
            std::fs::read(fixture_trash.join("reviewed.dmg")).unwrap(),
            b"move"
        );
        assert!(!captured.exists());
        assert_eq!(result.logical_bytes_removed, 3);
        assert_eq!(result.bytes_ready_to_reclaim, 4);
        let downloads = result
            .feature_results
            .iter()
            .find(|feature| feature.feature == FfiFeature::DownloadsClean)
            .unwrap();
        assert_eq!(downloads.logical_bytes_removed, 0);
        assert_eq!(downloads.bytes_ready_to_reclaim, 4);
    }

    #[test]
    fn failed_trash_move_preserves_follow_up_from_a_successful_trash_move() {
        let temp = tempfile::tempdir().unwrap();
        let fixture_trash = temp.path().join("fixture-trash");
        std::fs::create_dir(&fixture_trash).unwrap();
        // System Junk no longer uses the Trash: two Downloads items, one moved, one refused.
        let moved = fixture_file(temp.path(), "Downloads/a-moved.dmg", b"gone");
        let trash = fixture_file(temp.path(), "Downloads/z-trash.dmg", b"stay");
        let conflict = fixture_file(&fixture_trash, "z-trash.dmg", b"existing");
        let mut scan = empty_detailed_scan();
        scan.my_clutter.downloads_items.push(DownloadItem {
            path: moved.clone(),
            size: 4,
            category: DownloadCategory::Installer,
            last_modified: None,
            age_days: 30,
            reason: "Installer disk image".into(),
        });
        scan.my_clutter.downloads_items.push(DownloadItem {
            path: trash.clone(),
            size: 4,
            category: DownloadCategory::Installer,
            last_modified: None,
            age_days: 30,
            reason: "Installer disk image".into(),
        });
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared(&scan, temp.path()));
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));
        let context = SmartCareRunContext::fixture_with_trash(temp.path(), &fixture_trash, &log);

        let result = run_smart_care_request_with_context(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: items
                    .iter()
                    .map(|item| crate::ffi::FfiSmartCareSelection {
                        item_id: item.id.clone(),
                        mode: item.default_mode,
                    })
                    .collect(),
            },
            &context,
            &crate::ffi::CancellationToken::new(),
            |_| {},
        )
        .unwrap();

        assert_eq!(
            result.status,
            crate::ffi::FfiSmartCareRunStatus::PartialFailure
        );
        assert!(result.requires_follow_up);
        assert!(!moved.exists());
        assert_eq!(
            std::fs::read(fixture_trash.join("a-moved.dmg")).unwrap(),
            b"gone"
        );
        assert!(trash.exists());
        assert_eq!(std::fs::read(conflict).unwrap(), b"existing");
        assert_eq!(result.logical_bytes_removed, 0);
        assert_eq!(result.bytes_ready_to_reclaim, 4);
    }

    #[test]
    fn smart_care_progress_is_typed_bounded_and_path_redacted() {
        let temp = tempfile::tempdir().unwrap();
        let path = fixture_file(temp.path(), "secret.cache", b"data");
        let mut scan = empty_detailed_scan();
        scan.junk_files.junk_files.push(junk(path, 4, true));
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared(&scan, temp.path()));
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));
        let context = SmartCareRunContext::fixture(temp.path(), &log);
        let progress = Arc::new(StdMutex::new(Vec::new()));
        let received = Arc::clone(&progress);

        let result = run_smart_care_request_with_context(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: vec![selection(&items[0])],
            },
            &context,
            &crate::ffi::CancellationToken::new(),
            move |update| received.lock().unwrap().push(update),
        )
        .unwrap();

        assert_eq!(result.status, crate::ffi::FfiSmartCareRunStatus::Succeeded);
        let progress = progress.lock().unwrap();
        assert!(!progress.is_empty());
        assert!(progress.iter().all(|update| {
            update.percentage >= 0.0
                && update.percentage <= 100.0
                && !update
                    .message
                    .contains(temp.path().to_string_lossy().as_ref())
                && !update.message.contains("secret.cache")
        }));
        assert_eq!(progress.last().unwrap().percentage, 100.0);
    }

    #[test]
    fn production_review_scope_never_authorizes_temp_fixture_root() {
        let temp = tempfile::tempdir().unwrap();
        let path = fixture_file(temp.path(), "fixture.cache", b"safe");
        let mut scan = empty_detailed_scan();
        scan.junk_files.junk_files.push(junk(path, 4, true));

        let result = prepare_smart_care_scan(&scan, Instant::now());

        assert!(matches!(result, Err(EmeraldError::PermissionDenied { .. })));
    }

    #[test]
    fn an_excluded_file_is_never_offered_by_smart_care_and_is_counted() {
        use crate::cleaner::user_exclusions::{install_for_this_thread, test_support::FixedSource};
        let temp = tempfile::tempdir().unwrap();
        let offered = fixture_file(temp.path(), "safe.cache", b"safe");
        let excluded = fixture_file(temp.path(), "keep.cache", b"keep");
        let mut scan = empty_detailed_scan();
        scan.junk_files.junk_files.push(junk(offered, 4, true));
        scan.junk_files
            .junk_files
            .push(junk(excluded.clone(), 4, true));
        let _source = FixedSource::install(&[&excluded.canonicalize().unwrap()], 1);

        let result = prepared(&scan, temp.path());
        install_for_this_thread(None);

        let titles: Vec<_> = result
            .review_items
            .iter()
            .map(|item| item.title.as_str())
            .collect();
        assert!(titles.contains(&"safe.cache"), "{titles:?}");
        assert!(!titles.contains(&"keep.cache"), "{titles:?}");
        assert_eq!(result.excluded_count, 1);
    }

    #[test]
    fn safe_system_junk_requires_explicit_selection_and_is_deleted_at_once() {
        let temp = tempfile::tempdir().unwrap();
        let path = fixture_file(temp.path(), "safe.cache", b"safe");
        let mut scan = empty_detailed_scan();
        scan.junk_files.junk_files.push(junk(path, 4, true));

        let result = prepared(&scan, temp.path());
        let item = item_for_file(&result, "safe.cache");

        assert_eq!(item.feature, FfiFeature::SystemJunkClean);
        assert!(!item.default_selected);
        assert_eq!(item.default_mode, FfiDeletionMode::PermanentDelete);
        assert_eq!(
            item.allowed_modes,
            [FfiDeletionMode::PermanentDelete, FfiDeletionMode::Trash]
        );
        assert!(item.requires_explicit_selection);
        assert_eq!(result.default_selected_logical_bytes, 0);
    }

    #[test]
    fn unsafe_system_junk_is_visible_but_not_selectable() {
        let temp = tempfile::tempdir().unwrap();
        let path = fixture_file(temp.path(), "unsafe.cache", b"unsafe");
        let user_authored = fixture_file(temp.path(), "user-backup.zip", b"backup");
        let mut scan = empty_detailed_scan();
        scan.junk_files.junk_files.push(junk(path, 6, false));
        scan.junk_files.junk_files.push(FileInfo {
            path: user_authored,
            size: 6,
            category: JunkCategory::IOSBackup,
            modified: None,
            is_safe_to_delete: true,
        });

        let result = prepared(&scan, temp.path());
        let item = item_for_file(&result, "unsafe.cache");
        let backup = item_for_file(&result, "user-backup.zip");

        assert!(!item.default_selected);
        assert!(item.allowed_modes.is_empty());
        assert!(item.requires_explicit_selection);
        assert!(!backup.default_selected);
        assert!(backup.allowed_modes.is_empty());
        assert!(result.session.feature_previews.is_empty());
    }

    #[test]
    fn recoverable_unmodified_mail_is_selected_but_modified_mail_is_not() {
        let temp = tempfile::tempdir().unwrap();
        let recoverable = fixture_file(temp.path(), "recoverable.pdf", b"copy");
        let modified = fixture_file(temp.path(), "modified.pdf", b"edited");
        let mut scan = empty_detailed_scan();
        scan.mail_attachments.push(mail(
            recoverable,
            4,
            MailAttachmentRecoverability::RecoverableUnmodified,
        ));
        scan.mail_attachments.push(mail(
            modified,
            6,
            MailAttachmentRecoverability::UserModified,
        ));

        let result = prepared(&scan, temp.path());
        let recoverable = item_for_file(&result, "recoverable.pdf");
        let modified = item_for_file(&result, "modified.pdf");

        assert!(recoverable.default_selected);
        assert_eq!(
            recoverable.allowed_modes,
            [FfiDeletionMode::PermanentDelete]
        );
        assert!(!modified.default_selected);
        assert!(modified.allowed_modes.is_empty());
    }

    #[test]
    fn captured_trash_entries_are_selected_for_permanent_delete() {
        let temp = tempfile::tempdir().unwrap();
        let path = fixture_file(temp.path(), "already-trashed.txt", b"trash");
        let mut scan = empty_detailed_scan();
        scan.trash_bins.push(TrashBin {
            path: temp.path().to_path_buf(),
            size: 5,
            file_count: 1,
            entries: vec![TrashEntry::capture(path, 5).unwrap()],
        });

        let result = prepared(&scan, temp.path());
        let item = item_for_file(&result, "already-trashed.txt");

        assert_eq!(item.feature, FfiFeature::EmptyTrash);
        assert!(item.default_selected);
        assert_eq!(item.default_mode, FfiDeletionMode::PermanentDelete);
        assert_eq!(
            result.session.feature_previews[&FfiFeature::EmptyTrash].len(),
            1
        );
    }

    #[test]
    fn threat_defaults_to_quarantine() {
        let temp = tempfile::tempdir().unwrap();
        let path = fixture_file(temp.path(), "threat.bin", b"bad");
        let mut scan = empty_detailed_scan();
        scan.protection.threats.push(ThreatInfo {
            path,
            threat_name: "Fixture.Threat".into(),
            severity: ThreatSeverity::High,
            category: ThreatCategory::Malware,
            description: "fixture".into(),
            matched_rule: "fixture-rule".into(),
        });

        let result = prepared(&scan, temp.path());
        let item = item_for_file(&result, "threat.bin");

        assert_eq!(item.feature, FfiFeature::MalwareHandleThreat);
        assert!(item.default_selected);
        assert_eq!(item.default_mode, FfiDeletionMode::Quarantine);
        assert_eq!(item.allowed_modes, [FfiDeletionMode::Quarantine]);
        assert_eq!(result.session.specialized_action_capabilities.len(), 1);
        assert!(result.session.feature_previews.is_empty());
    }

    #[test]
    fn threat_overlap_is_emitted_once_with_quarantine_authority() {
        let temp = tempfile::tempdir().unwrap();
        let path = fixture_file(temp.path(), "downloaded-threat.dmg", b"bad");
        let mut scan = empty_detailed_scan();
        scan.my_clutter.downloads_items.push(DownloadItem {
            path: path.clone(),
            size: 3,
            category: DownloadCategory::Installer,
            last_modified: None,
            age_days: 1,
            reason: "Downloaded installer".into(),
        });
        scan.protection.threats.push(ThreatInfo {
            path,
            threat_name: "Fixture.Threat".into(),
            severity: ThreatSeverity::High,
            category: ThreatCategory::Malware,
            description: "fixture".into(),
            matched_rule: "fixture-rule".into(),
        });

        let result = prepared(&scan, temp.path());

        assert_eq!(result.review_items.len(), 1);
        assert_eq!(
            result.review_items[0].feature,
            FfiFeature::MalwareHandleThreat
        );
        assert!(result.review_items[0]
            .detail
            .contains("Downloaded installer"));
        assert!(result.session.feature_previews.is_empty());
        assert_eq!(result.session.specialized_action_capabilities.len(), 1);
    }

    #[test]
    fn threat_that_was_duplicate_keeper_promotes_a_remaining_keeper() {
        let temp = tempfile::tempdir().unwrap();
        let threat_path = fixture_file(temp.path(), "a", b"same");
        let remaining = fixture_file(temp.path(), "remaining-copy.bin", b"same");
        let mut scan = empty_detailed_scan();
        scan.my_clutter
            .duplicate_groups
            .push(vec![remaining, threat_path.clone()]);
        scan.protection.threats.push(ThreatInfo {
            path: threat_path,
            threat_name: "Fixture.Threat".into(),
            severity: ThreatSeverity::High,
            category: ThreatCategory::Malware,
            description: "fixture".into(),
            matched_rule: "fixture-rule".into(),
        });

        let result = prepared(&scan, temp.path());
        let duplicate_items: Vec<_> = result
            .review_items
            .iter()
            .filter(|item| item.feature == FfiFeature::DuplicatesClean)
            .collect();

        assert_eq!(duplicate_items.len(), 1);
        assert!(duplicate_items[0].allowed_modes.is_empty());
        assert_eq!(
            duplicate_items
                .iter()
                .filter(|item| item.allowed_modes.is_empty())
                .count(),
            1
        );
        assert!(result.session.feature_previews.is_empty());
        assert_eq!(result.session.duplicate_group_keepers.len(), 1);
    }

    #[test]
    fn downloads_large_old_similar_and_duplicates_are_never_default_selected() {
        let temp = tempfile::tempdir().unwrap();
        let download = fixture_file(temp.path(), "download.dmg", b"down");
        let large_file = fixture_file(temp.path(), "large.bin", b"large");
        let old_file = fixture_file(temp.path(), "old.bin", b"old");
        let similar_keeper = fixture_file(temp.path(), "similar-best.png", b"best");
        let similar_copy = fixture_file(temp.path(), "similar-copy.png", b"copy");
        let duplicate_keeper = fixture_file(temp.path(), "d", b"same");
        let duplicate_copy = fixture_file(temp.path(), "duplicate-copy.bin", b"same");
        let mut scan = empty_detailed_scan();
        scan.my_clutter.downloads_items.push(DownloadItem {
            path: download,
            size: 4,
            category: DownloadCategory::Installer,
            last_modified: None,
            age_days: 30,
            reason: "Installer disk image".into(),
        });
        scan.my_clutter.large_files.push(large(large_file, 5, 1));
        scan.my_clutter.old_files.push(large(old_file, 3, 400));
        scan.my_clutter
            .similar_image_groups
            .push(SimilarImageGroup {
                images: vec![
                    image(similar_keeper, 4, 20, 20),
                    image(similar_copy, 4, 10, 10),
                ],
                total_size: 8,
                recoverable_size: 4,
            });
        scan.my_clutter
            .duplicate_groups
            .push(vec![duplicate_copy, duplicate_keeper]);

        let result = prepared(&scan, temp.path());
        let user_clutter: Vec<_> = result
            .review_items
            .iter()
            .filter(|item| {
                matches!(
                    item.feature,
                    FfiFeature::DownloadsClean
                        | FfiFeature::LargeOldFilesClean
                        | FfiFeature::SimilarImagesClean
                        | FfiFeature::DuplicatesClean
                )
            })
            .collect();

        assert_eq!(user_clutter.len(), 6);
        assert!(user_clutter.iter().all(|item| !item.default_selected));
    }

    #[test]
    fn duplicate_group_has_one_unselectable_identity_verified_keeper() {
        let temp = tempfile::tempdir().unwrap();
        let shortest = fixture_file(temp.path(), "a", b"same");
        let longer = fixture_file(temp.path(), "duplicate-copy.bin", b"same");
        let mut scan = empty_detailed_scan();
        scan.my_clutter
            .duplicate_groups
            .push(vec![longer, shortest]);

        let result = prepared(&scan, temp.path());
        let duplicate_items: Vec<_> = result
            .review_items
            .iter()
            .filter(|item| item.feature == FfiFeature::DuplicatesClean)
            .collect();

        assert_eq!(duplicate_items.len(), 2);
        assert_eq!(
            duplicate_items
                .iter()
                .filter(|item| item.allowed_modes.is_empty())
                .count(),
            1
        );
        let keeper = duplicate_items
            .iter()
            .find(|item| item.allowed_modes.is_empty())
            .expect("one keeper must be visible but unselectable");
        assert_eq!(keeper.title, "a");
        assert!(keeper.group_id.is_some());
        let stored_keeper = result
            .session
            .duplicate_group_keepers
            .get(keeper.group_id.as_deref().unwrap())
            .unwrap();
        assert_eq!(stored_keeper.item_id, keeper.id);
        let keeper_target = &result
            .session
            .canonical_targets_for_item(&stored_keeper.item_id)
            .unwrap()[0];
        assert_eq!(
            stored_keeper.identity,
            crate::cleaner::FileIdentity::capture(keeper_target).unwrap()
        );
    }

    #[test]
    fn replaced_duplicate_keeper_promotes_verified_member_before_preview() {
        let temp = tempfile::tempdir().unwrap();
        let keeper = fixture_file(temp.path(), "a", b"same");
        let first_copy = fixture_file(temp.path(), "copy-b", b"same");
        let second_copy = fixture_file(temp.path(), "copy-c", b"same");
        let displaced = temp.path().join("displaced-keeper");
        let hook_keeper = keeper.clone();
        let hook = std::sync::Arc::new(move || {
            std::fs::rename(&hook_keeper, &displaced).unwrap();
            std::fs::write(&hook_keeper, b"swap").unwrap();
        });
        let mut scan = empty_detailed_scan();
        scan.my_clutter
            .duplicate_groups
            .push(vec![second_copy, keeper, first_copy]);

        let result = prepared_with_hook(&scan, temp.path(), hook);
        let duplicate_items: Vec<_> = result
            .review_items
            .iter()
            .filter(|item| item.feature == FfiFeature::DuplicatesClean)
            .collect();

        assert_eq!(duplicate_items.len(), 3);
        assert_eq!(
            duplicate_items
                .iter()
                .filter(|item| !item.allowed_modes.is_empty())
                .count(),
            1
        );
        let keeper = duplicate_items
            .iter()
            .find(|item| item.title == "copy-b")
            .unwrap();
        assert!(keeper.allowed_modes.is_empty());
        assert_eq!(result.session.duplicate_group_keepers.len(), 1);
        let stored_keeper = result
            .session
            .duplicate_group_keepers
            .values()
            .next()
            .unwrap();
        assert_eq!(stored_keeper.item_id, keeper.id);
        let target = &result
            .session
            .canonical_targets_for_item(&stored_keeper.item_id)
            .unwrap()[0];
        assert_eq!(
            stored_keeper.identity,
            crate::cleaner::FileIdentity::capture(target).unwrap()
        );
        assert_eq!(
            result.session.feature_previews[&FfiFeature::DuplicatesClean].len(),
            1
        );
    }

    #[test]
    fn missing_duplicate_keeper_with_no_replacement_revokes_group_preview() {
        let temp = tempfile::tempdir().unwrap();
        let keeper = fixture_file(temp.path(), "a", b"same");
        let copy = fixture_file(temp.path(), "copy-b", b"same");
        let displaced = temp.path().join("displaced-keeper");
        let hook_keeper = keeper.clone();
        let hook = std::sync::Arc::new(move || {
            std::fs::rename(&hook_keeper, &displaced).unwrap();
        });
        let mut scan = empty_detailed_scan();
        scan.my_clutter.duplicate_groups.push(vec![copy, keeper]);

        let result = prepared_with_hook(&scan, temp.path(), hook);
        let duplicate_items: Vec<_> = result
            .review_items
            .iter()
            .filter(|item| item.feature == FfiFeature::DuplicatesClean)
            .collect();

        assert_eq!(duplicate_items.len(), 2);
        assert!(duplicate_items
            .iter()
            .all(|item| item.allowed_modes.is_empty()));
        assert_eq!(result.session.duplicate_group_keepers.len(), 1);
        let stored_keeper = result
            .session
            .duplicate_group_keepers
            .values()
            .next()
            .unwrap();
        let stored_item = result
            .session
            .review_items
            .get(&stored_keeper.item_id)
            .unwrap();
        assert_eq!(stored_item.title, "copy-b");
        assert!(!result
            .session
            .feature_previews
            .contains_key(&FfiFeature::DuplicatesClean));
    }

    #[test]
    fn overlapping_clutter_path_is_emitted_once_with_all_reasons() {
        let temp = tempfile::tempdir().unwrap();
        let junk_alias = fixture_file(temp.path(), "junk-alias.zip", b"overlap");
        let download_alias = temp.path().join("download-alias.zip");
        let old_alias = temp.path().join("old-alias.zip");
        std::fs::hard_link(&junk_alias, &download_alias).unwrap();
        std::fs::hard_link(&junk_alias, &old_alias).unwrap();
        let mut scan = empty_detailed_scan();
        scan.junk_files.junk_files.push(junk(junk_alias, 7, true));
        scan.my_clutter.downloads_items.push(DownloadItem {
            path: download_alias,
            size: 7,
            category: DownloadCategory::ArchiveRemnant,
            last_modified: None,
            age_days: 500,
            reason: "Extracted archive remains".into(),
        });
        scan.my_clutter.old_files.push(large(old_alias, 7, 500));

        let result = prepared(&scan, temp.path());
        let matching: Vec<_> = result
            .review_items
            .iter()
            .filter(|item| item.detail.contains("Extracted archive remains"))
            .collect();

        assert_eq!(matching.len(), 1);
        assert_eq!(matching[0].feature, FfiFeature::DownloadsClean);
        assert_eq!(matching[0].title, "download-alias.zip");
        assert!(matching[0].detail.contains("System Junk"));
        assert!(matching[0].detail.contains("Extracted archive remains"));
        assert!(matching[0].detail.contains("Old file"));
        assert_eq!(
            result.session.feature_previews[&FfiFeature::DownloadsClean].len(),
            1
        );
    }

    #[test]
    fn unsafe_generated_alias_cannot_suppress_exact_trash_entry() {
        let temp = tempfile::tempdir().unwrap();
        let junk_alias = fixture_file(temp.path(), "unsafe-junk.cache", b"same");
        let mail_alias = temp.path().join("modified-mail.cache");
        let trash_alias = temp.path().join("captured-trash.cache");
        std::fs::hard_link(&junk_alias, &mail_alias).unwrap();
        std::fs::hard_link(&junk_alias, &trash_alias).unwrap();
        let mut scan = empty_detailed_scan();
        scan.junk_files.junk_files.push(junk(junk_alias, 4, false));
        scan.mail_attachments.push(mail(
            mail_alias,
            4,
            MailAttachmentRecoverability::UserModified,
        ));
        scan.trash_bins.push(TrashBin {
            path: temp.path().to_path_buf(),
            size: 4,
            file_count: 1,
            entries: vec![TrashEntry::capture(trash_alias, 4).unwrap()],
        });

        let result = prepared(&scan, temp.path());

        assert_eq!(result.review_items.len(), 1);
        assert_eq!(result.review_items[0].feature, FfiFeature::EmptyTrash);
        assert_eq!(result.review_items[0].title, "captured-trash.cache");
        assert!(result.review_items[0].default_selected);
        assert!(result.review_items[0].detail.contains("System Junk"));
        assert!(result.review_items[0].detail.contains("locally modified"));
        assert!(result.review_items[0]
            .detail
            .contains("Captured Trash entry"));
        assert_eq!(
            result.session.feature_previews[&FfiFeature::EmptyTrash].len(),
            1
        );
    }

    #[test]
    fn same_size_replacement_downgrades_only_changed_generic_candidate() {
        let temp = tempfile::tempdir().unwrap();
        let stable = fixture_file(temp.path(), "stable.cache", b"same");
        let changed = fixture_file(temp.path(), "changed.cache", b"same");
        let displaced = temp.path().join("changed-before-capture.cache");
        let hook_path = changed.clone();
        let hook = std::sync::Arc::new(move || {
            std::fs::rename(&hook_path, &displaced).unwrap();
            std::fs::write(&hook_path, b"swap").unwrap();
        });
        let mut scan = empty_detailed_scan();
        scan.junk_files.junk_files.push(junk(stable, 4, true));
        scan.junk_files.junk_files.push(junk(changed, 4, true));

        let result = prepared_with_hook(&scan, temp.path(), hook);
        let stable = item_for_file(&result, "stable.cache");
        let changed = item_for_file(&result, "changed.cache");

        assert!(!stable.default_selected);
        assert_eq!(
            stable.allowed_modes,
            [FfiDeletionMode::PermanentDelete, FfiDeletionMode::Trash]
        );
        assert!(stable.requires_explicit_selection);
        assert!(!changed.default_selected);
        assert!(changed.allowed_modes.is_empty());
        assert_eq!(
            result.session.feature_previews[&FfiFeature::SystemJunkClean].len(),
            1
        );
    }

    #[test]
    fn same_size_trash_replacement_cannot_receive_preview_authority() {
        let temp = tempfile::tempdir().unwrap();
        let trash_path = fixture_file(temp.path(), "captured-trash.txt", b"same");
        let displaced = temp.path().join("trash-before-capture.txt");
        let hook_path = trash_path.clone();
        let hook = std::sync::Arc::new(move || {
            std::fs::rename(&hook_path, &displaced).unwrap();
            std::fs::write(&hook_path, b"swap").unwrap();
        });
        let mut scan = empty_detailed_scan();
        scan.trash_bins.push(TrashBin {
            path: temp.path().to_path_buf(),
            size: 4,
            file_count: 1,
            entries: vec![TrashEntry::capture(trash_path, 4).unwrap()],
        });

        let result = prepared_with_hook(&scan, temp.path(), hook);
        let item = item_for_file(&result, "captured-trash.txt");

        assert!(!item.default_selected);
        assert!(item.allowed_modes.is_empty());
        assert!(!result
            .session
            .feature_previews
            .contains_key(&FfiFeature::EmptyTrash));
    }

    #[test]
    fn trash_replacement_before_normalization_is_visible_without_authority() {
        let temp = tempfile::tempdir().unwrap();
        let trash_path = fixture_file(temp.path(), "scanned-trash.txt", b"same");
        let entry = TrashEntry::capture(trash_path.clone(), 4).unwrap();
        std::fs::rename(&trash_path, temp.path().join("displaced-trash.txt")).unwrap();
        std::fs::write(&trash_path, b"swap").unwrap();
        let mut scan = empty_detailed_scan();
        scan.trash_bins.push(TrashBin {
            path: temp.path().to_path_buf(),
            size: 4,
            file_count: 1,
            entries: vec![entry],
        });

        let result = prepared(&scan, temp.path());
        let item = item_for_file(&result, "scanned-trash.txt");

        assert!(!item.default_selected);
        assert!(item.allowed_modes.is_empty());
        assert!(item.detail.contains("identity changed since scan"));
        assert!(!result
            .session
            .feature_previews
            .contains_key(&FfiFeature::EmptyTrash));
    }

    #[test]
    fn same_size_threat_replacement_cannot_receive_quarantine_authority() {
        let temp = tempfile::tempdir().unwrap();
        let threat_path = fixture_file(temp.path(), "captured-threat.bin", b"same");
        let displaced = temp.path().join("threat-before-capture.bin");
        let hook_path = threat_path.clone();
        let hook = std::sync::Arc::new(move || {
            std::fs::rename(&hook_path, &displaced).unwrap();
            std::fs::write(&hook_path, b"swap").unwrap();
        });
        let mut scan = empty_detailed_scan();
        scan.protection.threats.push(ThreatInfo {
            path: threat_path,
            threat_name: "Fixture.Threat".into(),
            severity: ThreatSeverity::High,
            category: ThreatCategory::Malware,
            description: "fixture".into(),
            matched_rule: "fixture-rule".into(),
        });

        let result = prepared_with_hook(&scan, temp.path(), hook);
        let item = item_for_file(&result, "captured-threat.bin");

        assert!(!item.default_selected);
        assert!(item.allowed_modes.is_empty());
        assert!(result.session.specialized_action_capabilities.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn threat_symlink_redirect_is_hard_failure_not_identity_downgrade() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let threat_path = fixture_file(temp.path(), "captured-threat.bin", b"same");
        let redirect = fixture_file(temp.path(), "redirect.bin", b"swap");
        let displaced = temp.path().join("threat-before-capture.bin");
        let hook_path = threat_path.clone();
        let hook = std::sync::Arc::new(move || {
            std::fs::rename(&hook_path, &displaced).unwrap();
            symlink(&redirect, &hook_path).unwrap();
        });
        let mut scan = empty_detailed_scan();
        scan.protection.threats.push(ThreatInfo {
            path: threat_path,
            threat_name: "Fixture.Threat".into(),
            severity: ThreatSeverity::High,
            category: ThreatCategory::Malware,
            description: "fixture".into(),
            matched_rule: "fixture-rule".into(),
        });

        let result = prepare_smart_care_scan_with_context(
            &scan,
            Instant::now(),
            &SmartCareBuildContext::fixture(temp.path(), Some(hook)),
        );

        assert!(matches!(result, Err(EmeraldError::PermissionDenied { .. })));
    }

    #[test]
    fn photos_library_similar_image_is_follow_up_not_raw_delete() {
        let temp = tempfile::tempdir().unwrap();
        let library = temp.path().join("Fixture.photoslibrary/originals");
        let first = fixture_file(&library, "first.png", b"first");
        let second = fixture_file(&library, "second.png", b"second");
        let mut scan = empty_detailed_scan();
        scan.my_clutter
            .similar_image_groups
            .push(SimilarImageGroup {
                images: vec![image(first, 5, 20, 20), image(second, 6, 10, 10)],
                total_size: 11,
                recoverable_size: 6,
            });

        let result = prepared(&scan, temp.path());

        assert!(result.review_items.is_empty());
        assert!(result.session.feature_previews.is_empty());
        assert_eq!(result.follow_up_actions.len(), 1);
        assert_eq!(
            result.follow_up_actions[0].feature,
            FfiFeature::SimilarImagesClean
        );
        assert_eq!(
            result.follow_up_actions[0].required_action,
            FfiDeletionMode::PlatformManaged
        );
        assert_eq!(result.follow_up_actions[0].logical_bytes, 6);
    }

    #[test]
    fn running_browser_cleanup_requires_follow_up_instead_of_quit() {
        let temp = tempfile::tempdir().unwrap();
        let running = fixture_file(temp.path(), "running-history.db", b"history");
        let stopped = fixture_file(temp.path(), "stopped-history.db", b"stopped");
        let mut scan = empty_detailed_scan();
        scan.browser_data.push(BrowserData {
            browser: Browser::Safari,
            data_paths: vec![running],
            total_size: 7,
            is_installed: true,
            is_running: true,
        });
        scan.browser_data.push(BrowserData {
            browser: Browser::Firefox,
            data_paths: vec![stopped],
            total_size: 7,
            is_installed: true,
            is_running: false,
        });

        let result = prepared(&scan, temp.path());

        assert_eq!(result.follow_up_actions.len(), 1);
        assert_eq!(
            result.follow_up_actions[0].feature,
            FfiFeature::BrowserPrivacyClean
        );
        assert!(result.follow_up_actions[0].detail.contains("Safari"));
        let stopped = item_for_file(&result, "stopped-history.db");
        assert!(stopped.default_selected);
        assert_eq!(stopped.feature, FfiFeature::BrowserPrivacyClean);
        assert_eq!(
            result.session.feature_previews[&FfiFeature::BrowserPrivacyClean].len(),
            1
        );
    }

    #[test]
    fn speed_apps_cloud_and_platform_actions_are_follow_up_only() {
        let temp = tempfile::tempdir().unwrap();
        let mut scan = empty_detailed_scan();
        scan.speed_diagnosis
            .recommendations
            .push(SpeedRecommendation {
                task: OptimizationTask::FlushDNSCache,
                priority: RecommendationPriority::Low,
                reason: "Fixture speed recommendation".into(),
                estimated_improvement: "Fixture improvement".into(),
            });
        scan.applications.updatable_count = 2;
        scan.cloud_summary = Some(crate::cloud::CloudScanResult {
            providers: Vec::new(),
            total_cloud_size: 100,
            total_evictable_size: 40,
            total_reclaimable_size: 40,
            total_large_files: 1,
            total_old_files: 1,
            scan_duration_ms: 1,
        });

        let result = prepared(&scan, temp.path());
        let features: std::collections::HashSet<_> = result
            .follow_up_actions
            .iter()
            .map(|action| action.feature)
            .collect();

        assert_eq!(result.follow_up_actions.len(), 3);
        assert!(features.contains(&FfiFeature::SpeedActionExecute));
        assert!(features.contains(&FfiFeature::UpdaterBulkUpdate));
        assert!(features.contains(&FfiFeature::CloudEvict));
        assert!(result.review_items.is_empty());
        assert!(result.session.feature_previews.is_empty());
    }

    #[test]
    fn smart_care_session_token_is_random_and_not_a_path() {
        let store = SmartCareSessionStore::default();
        let first = store.install(session(Instant::now())).unwrap();
        let second = store.install(session(Instant::now())).unwrap();

        assert_ne!(first, second);
        assert_eq!(first.len(), 64);
        assert!(first.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert!(!std::path::Path::new(&first).is_absolute());
        assert!(!first.contains(std::path::MAIN_SEPARATOR));
    }

    #[test]
    fn new_scan_invalidates_previous_session() {
        let store = SmartCareSessionStore::default();
        let old_token = store.install(session(Instant::now())).unwrap();

        store.invalidate();
        let new_token = store.install(session(Instant::now())).unwrap();

        assert_ne!(old_token, new_token);
        assert!(store.take_for_run(&old_token, TTL).is_err());
        assert!(store.take_for_run(&new_token, TTL).is_ok());
    }

    #[test]
    fn later_started_scan_that_finishes_first_remains_current() {
        let store = SmartCareSessionStore::default();
        let scan_a = store.begin_scan();
        let scan_b = store.begin_scan();
        let not_cancelled = AtomicBool::new(false);

        let token_b = store
            .install_for_scan(scan_b, session(Instant::now()), &not_cancelled)
            .unwrap();
        let stale_a = store.install_for_scan(scan_a, session(Instant::now()), &not_cancelled);

        assert!(stale_a.is_err());
        assert!(store.take_for_run(&token_b, TTL).is_ok());
    }

    #[test]
    fn late_cancelled_scan_publishes_no_session_authority() {
        let store = SmartCareSessionStore::default();
        let generation = store.begin_scan();
        let cancelled = AtomicBool::new(false);

        cancelled.store(true, Ordering::Release);
        let publication = store.install_for_scan(generation, session(Instant::now()), &cancelled);

        assert!(publication.is_err());
        assert!(store
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .current
            .is_none());
    }

    #[test]
    fn expired_session_is_rejected_and_removed() {
        let store = SmartCareSessionStore::default();
        let captured_at = Instant::now() - TTL - Duration::from_secs(1);
        let token = store.install(session(captured_at)).unwrap();

        assert!(store.take_for_run(&token, TTL).is_err());
        assert!(store.take_for_run(&token, TTL).is_err());
    }

    #[test]
    fn unknown_token_never_resolves_to_current_session() {
        let store = SmartCareSessionStore::default();
        let current_token = store.install(session(Instant::now())).unwrap();

        assert!(store.take_for_run("not-the-current-token", TTL).is_err());
        assert!(store.take_for_run(&current_token, TTL).is_ok());
    }

    #[test]
    fn begin_run_consumes_session_before_first_mutation() {
        let store = SmartCareSessionStore::default();
        let token = store.install(session(Instant::now())).unwrap();

        let _begun_run = store.take_for_run(&token, TTL).unwrap();

        assert!(store.take_for_run(&token, TTL).is_err());
    }

    #[test]
    fn review_item_id_does_not_authorize_a_raw_path() {
        let fixture_path = PathBuf::from("/tmp/emerald-smart-care-fixture/private.txt");
        let mut stored = session(Instant::now());
        let item_id = stored
            .insert_review_item(
                FfiSmartCareReviewItem {
                    id: fixture_path.display().to_string(),
                    feature: FfiFeature::DownloadsClean,
                    title: "Private file".into(),
                    detail: "Display-only detail".into(),
                    logical_bytes: 7,
                    default_selected: false,
                    allowed_modes: vec![FfiDeletionMode::Trash],
                    default_mode: FfiDeletionMode::Trash,
                    requires_explicit_selection: true,
                    group_id: None,
                },
                vec![fixture_path.clone()],
            )
            .unwrap();

        assert_ne!(item_id, fixture_path.to_string_lossy());
        assert!(stored
            .canonical_targets_for_item(fixture_path.to_string_lossy().as_ref())
            .is_none());
        assert_eq!(
            stored.canonical_targets_for_item(&item_id),
            Some([fixture_path].as_slice())
        );
    }

    #[test]
    fn public_errors_do_not_contain_fixture_paths() {
        let fixture_path = "/tmp/emerald-smart-care-fixture/private.txt";
        let error = format!("failed to delete {fixture_path}: permission denied");

        let public = public_item_error("review-7", &error);

        assert!(!public.contains(fixture_path));
        assert!(!public.contains("/tmp/"));
        assert!(public.contains("review-7"));
    }

    #[cfg(unix)]
    #[test]
    fn retained_mutation_recovery_is_local_follow_up_and_publicly_redacted() {
        use std::os::unix::fs::MetadataExt;

        let temp = tempfile::tempdir().unwrap();
        // System Junk deletes at once: a folder deleted part way that cannot be put back.
        fixture_file(temp.path(), "private-original.cache/a", b"a");
        fixture_file(temp.path(), "private-original.cache/b", b"b");
        let path = std::fs::canonicalize(temp.path().join("private-original.cache")).unwrap();
        let original_metadata = std::fs::symlink_metadata(&path).unwrap();
        let mut scan = empty_detailed_scan();
        scan.junk_files.junk_files.push(junk(path.clone(), 2, true));
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared(&scan, temp.path()));
        let item = items[0].clone();
        crate::cleaner::inject_staged_io_failure_after_first_unlink();
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));
        let progress = Arc::new(StdMutex::new(Vec::new()));
        let captured = Arc::clone(&progress);
        let result = run_smart_care_request_with_context(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token: token.clone(),
                selections: vec![selection(&item)],
            },
            &SmartCareRunContext::fixture(temp.path(), &log),
            &crate::ffi::CancellationToken::new(),
            move |update| captured.lock().unwrap().push(update),
        )
        .unwrap();
        assert_eq!(result.status, crate::ffi::FfiSmartCareRunStatus::Failed);
        assert!(result.requires_follow_up);
        let events = log.all();
        assert_eq!(events.len(), 1);
        let recovery_prefix = "retained cleanup recovery artifact: ";
        let retained_path = events[0]
            .local_details
            .iter()
            .find_map(|detail| detail.strip_prefix(recovery_prefix))
            .map(PathBuf::from)
            .expect("exact local retained recovery path");
        assert!(retained_path.exists());
        assert!(retained_path
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(".emerald-stage-"));
        let retained_metadata = std::fs::symlink_metadata(&retained_path).unwrap();
        let public_result = format!("{result:?}");
        let progress = progress.lock().unwrap();
        assert!(!progress.is_empty());
        let secrets = [
            temp.path().display().to_string(),
            path.display().to_string(),
            "private-original.cache".into(),
            retained_path.display().to_string(),
            ".emerald-stage-".into(),
            original_metadata.dev().to_string(),
            original_metadata.ino().to_string(),
            retained_metadata.dev().to_string(),
            retained_metadata.ino().to_string(),
        ];
        for secret in &secrets {
            assert!(!result
                .feature_results
                .iter()
                .flat_map(|f| &f.public_errors)
                .any(|e| e.contains(secret)));
            assert!(!public_result.contains(secret));
            assert!(progress
                .iter()
                .all(|update| !update.message.contains(secret)));
        }
        assert!(run_smart_care_request_with_context(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: vec![selection(&item)]
            },
            &SmartCareRunContext::fixture(temp.path(), &log),
            &crate::ffi::CancellationToken::new(),
            |_| {},
        )
        .is_err());
    }

    #[cfg(unix)]
    #[test]
    fn rollback_without_recovery_does_not_require_follow_up() {
        let temp = tempfile::tempdir().unwrap();
        let trash_root = temp.path().join("fixture-trash");
        std::fs::create_dir(&trash_root).unwrap();
        let path = fixture_file(temp.path(), "rollback.dmg", b"approved");
        std::fs::write(trash_root.join("rollback.dmg"), b"occupant").unwrap();
        let mut scan = empty_detailed_scan();
        scan.my_clutter.downloads_items.push(DownloadItem {
            path: path.clone(),
            size: 8,
            category: DownloadCategory::Installer,
            last_modified: None,
            age_days: 30,
            reason: "fixture".into(),
        });
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared(&scan, temp.path()));
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));
        let result = run_smart_care_request_with_context(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: vec![crate::ffi::FfiSmartCareSelection {
                    item_id: items[0].id.clone(),
                    mode: FfiDeletionMode::Trash,
                }],
            },
            &SmartCareRunContext::fixture_with_trash(temp.path(), &trash_root, &log),
            &crate::ffi::CancellationToken::new(),
            |_| {},
        )
        .unwrap();
        assert_eq!(result.status, crate::ffi::FfiSmartCareRunStatus::Failed);
        assert!(!result.requires_follow_up);
        assert!(path.exists());
        assert_eq!(std::fs::read(&path).unwrap(), b"approved");
        assert_eq!(
            std::fs::read(trash_root.join("rollback.dmg")).unwrap(),
            b"occupant"
        );
        assert_eq!(result.logical_bytes_removed, 0);
        assert_eq!(result.bytes_ready_to_reclaim, 0);
        let feature = result
            .feature_results
            .iter()
            .find(|feature| feature.feature == FfiFeature::DownloadsClean)
            .unwrap();
        assert_eq!(
            (feature.succeeded, feature.failed, feature.skipped),
            (0, 1, 0)
        );
        assert!(!std::fs::read_dir(temp.path())
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| entry
                .file_name()
                .to_string_lossy()
                .starts_with(".emerald-stage-")));
        assert!(log.all()[0]
            .local_details
            .iter()
            .all(|d| !d.contains("recovery artifact")));
    }

    #[cfg(unix)]
    #[test]
    fn indeterminate_trash_never_reports_ready_to_reclaim() {
        let temp = tempfile::tempdir().unwrap();
        let trash_root = temp.path().join("fixture-trash");
        std::fs::create_dir(&trash_root).unwrap();
        let path = fixture_file(temp.path(), "indeterminate.dmg", b"approved");
        let mut scan = empty_detailed_scan();
        scan.my_clutter.downloads_items.push(DownloadItem {
            path: path.clone(),
            size: 8,
            category: DownloadCategory::Installer,
            last_modified: None,
            age_days: 30,
            reason: "fixture".into(),
        });
        let executor_fired = Arc::new(AtomicBool::new(false));
        let fired = Arc::clone(&executor_fired);
        crate::cleaner::install_trash_executor_hook(move |staged| {
            fired.store(true, Ordering::SeqCst);
            std::fs::remove_file(staged).unwrap();
            Err("executor lost target".into())
        });
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared(&scan, temp.path()));
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));
        let progress = Arc::new(StdMutex::new(Vec::new()));
        let captured = Arc::clone(&progress);
        let result = run_smart_care_request_with_context(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: vec![crate::ffi::FfiSmartCareSelection {
                    item_id: items[0].id.clone(),
                    mode: FfiDeletionMode::Trash,
                }],
            },
            &SmartCareRunContext::fixture_with_trash(temp.path(), &trash_root, &log),
            &crate::ffi::CancellationToken::new(),
            move |update| captured.lock().unwrap().push(update),
        )
        .unwrap();
        assert!(executor_fired.load(Ordering::SeqCst));
        assert_eq!(result.status, crate::ffi::FfiSmartCareRunStatus::Failed);
        assert!(result.requires_follow_up);
        assert!(!path.exists());
        assert_eq!(result.logical_bytes_removed, 0);
        assert_eq!(result.bytes_ready_to_reclaim, 0);
        let feature = result
            .feature_results
            .iter()
            .find(|feature| feature.feature == FfiFeature::DownloadsClean)
            .unwrap();
        assert_eq!(
            (feature.succeeded, feature.failed, feature.skipped),
            (0, 1, 0)
        );
        let public = format!("{result:?}");
        for secret in [
            temp.path().display().to_string(),
            path.display().to_string(),
            "indeterminate.dmg".into(),
            ".emerald-stage-".into(),
        ] {
            assert!(!public.contains(&secret));
            assert!(progress
                .lock()
                .unwrap()
                .iter()
                .all(|update| !update.message.contains(&secret)));
        }
        assert!(log.all()[0]
            .local_details
            .iter()
            .any(|d| d.contains("cleanup recovery requires local follow-up")));
        assert!(log.all()[0]
            .local_details
            .iter()
            .all(|d| !d.contains("recovery artifact")));
    }

    #[cfg(unix)]
    #[test]
    fn retained_recovery_stops_later_features_and_consumes_replay_token() {
        let temp = tempfile::tempdir().unwrap();
        fixture_file(temp.path(), "first.cache/a", b"a");
        fixture_file(temp.path(), "first.cache/b", b"b");
        let first = std::fs::canonicalize(temp.path().join("first.cache")).unwrap();
        let second = fixture_file(temp.path(), "Downloads/second.dmg", b"second");
        let mut scan = empty_detailed_scan();
        scan.junk_files
            .junk_files
            .push(junk(first.clone(), 2, true));
        scan.my_clutter.downloads_items.push(DownloadItem {
            path: second.clone(),
            size: 6,
            category: DownloadCategory::Installer,
            last_modified: None,
            age_days: 30,
            reason: "fixture".into(),
        });
        // The first feature stops part way with a kept recovery folder: later features wait.
        crate::cleaner::inject_staged_io_failure_after_first_unlink();
        let store = SmartCareSessionStore::default();
        let (token, items) = install_prepared(&store, prepared(&scan, temp.path()));
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));
        let result = run_smart_care_request_with_context(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token: token.clone(),
                selections: items.iter().map(selection).collect(),
            },
            &SmartCareRunContext::fixture(temp.path(), &log),
            &crate::ffi::CancellationToken::new(),
            |_| {},
        )
        .unwrap();
        assert_eq!(result.status, crate::ffi::FfiSmartCareRunStatus::Failed);
        assert!(result.requires_follow_up);
        assert!(second.exists());
        let first_result = result
            .feature_results
            .iter()
            .find(|feature| feature.feature == FfiFeature::SystemJunkClean)
            .unwrap();
        assert_eq!(
            first_result.status,
            crate::ffi::FfiSmartCareRunStatus::Failed
        );
        assert_eq!((first_result.succeeded, first_result.failed), (0, 1));
        let skipped_result = result
            .feature_results
            .iter()
            .find(|feature| feature.feature == FfiFeature::DownloadsClean)
            .unwrap();
        assert_eq!(
            skipped_result.status,
            crate::ffi::FfiSmartCareRunStatus::Skipped
        );
        assert_eq!(
            (
                skipped_result.succeeded,
                skipped_result.failed,
                skipped_result.skipped
            ),
            (0, 0, 1)
        );
        assert!(log.all()[0]
            .local_details
            .iter()
            .any(|detail| detail.starts_with("retained cleanup recovery artifact: ")));
        assert!(run_smart_care_request_with_context(
            &store,
            crate::ffi::FfiSmartCareRunRequest {
                token,
                selections: items.iter().map(selection).collect()
            },
            &SmartCareRunContext::fixture(temp.path(), &log),
            &crate::ffi::CancellationToken::new(),
            |_| {}
        )
        .is_err());
    }
}
