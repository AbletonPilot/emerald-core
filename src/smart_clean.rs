//! App Store-safe Smart Clean component truth model.
//!
//! This module deliberately does not call the legacy `smart_scan` pipeline.
//! It defines the closed component boundary that selected-root scanners and
//! permission-free recommendation providers must satisfy before the App Store
//! UI can expose Smart Clean again.

use std::collections::HashSet;

/// A closed list of components allowed in the App Store Smart Clean plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SmartCleanComponent {
    UserCache,
    UserLog,
    XcodeJunk,
    Trash,
    DownloadsClutter,
    DuplicateDownloads,
    ApplicationLeftovers,
    MemoryPressureRecommendations,
    LoginItemRecommendations,
    BackgroundItemRecommendations,
}

/// Filesystem authority required by a component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmartCleanRootRequirement {
    NoAdditionalAccess,
    UserSelectedFolder,
}

/// Scanner implementation family assigned to a component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmartCleanScanner {
    FilesystemRules,
    DuplicateFinder,
    SystemMetrics,
    LoginItemInventory,
    BackgroundItemInventory,
}

/// Mutation boundary available after an explicit review.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmartCleanRemover {
    None,
    Trash,
}

/// Safety policy shown by the component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmartCleanSafety {
    RecommendationOnly,
    ReviewThenTrash,
}

/// Static definition used to construct a Smart Clean plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SmartCleanComponentDefinition {
    pub identifier: &'static str,
    pub component: SmartCleanComponent,
    pub root: SmartCleanRootRequirement,
    pub scanner: SmartCleanScanner,
    pub remover: SmartCleanRemover,
    pub safety: SmartCleanSafety,
    pub requires_user_grant: bool,
}

const fn selected_root_component(
    identifier: &'static str,
    component: SmartCleanComponent,
    scanner: SmartCleanScanner,
) -> SmartCleanComponentDefinition {
    SmartCleanComponentDefinition {
        identifier,
        component,
        root: SmartCleanRootRequirement::UserSelectedFolder,
        scanner,
        remover: SmartCleanRemover::Trash,
        safety: SmartCleanSafety::ReviewThenTrash,
        requires_user_grant: true,
    }
}

const fn recommendation_component(
    identifier: &'static str,
    component: SmartCleanComponent,
    scanner: SmartCleanScanner,
) -> SmartCleanComponentDefinition {
    SmartCleanComponentDefinition {
        identifier,
        component,
        root: SmartCleanRootRequirement::NoAdditionalAccess,
        scanner,
        remover: SmartCleanRemover::None,
        safety: SmartCleanSafety::RecommendationOnly,
        requires_user_grant: false,
    }
}

/// Complete V1 catalog. No component can select a raw path or a permanent
/// deletion implementation through this table.
pub const SMART_CLEAN_COMPONENTS: [SmartCleanComponentDefinition; 10] = [
    selected_root_component(
        "user-cache",
        SmartCleanComponent::UserCache,
        SmartCleanScanner::FilesystemRules,
    ),
    selected_root_component(
        "user-log",
        SmartCleanComponent::UserLog,
        SmartCleanScanner::FilesystemRules,
    ),
    selected_root_component(
        "xcode-junk",
        SmartCleanComponent::XcodeJunk,
        SmartCleanScanner::FilesystemRules,
    ),
    selected_root_component(
        "trash",
        SmartCleanComponent::Trash,
        SmartCleanScanner::FilesystemRules,
    ),
    selected_root_component(
        "downloads-clutter",
        SmartCleanComponent::DownloadsClutter,
        SmartCleanScanner::FilesystemRules,
    ),
    selected_root_component(
        "duplicate-downloads",
        SmartCleanComponent::DuplicateDownloads,
        SmartCleanScanner::DuplicateFinder,
    ),
    selected_root_component(
        "application-leftovers",
        SmartCleanComponent::ApplicationLeftovers,
        SmartCleanScanner::FilesystemRules,
    ),
    recommendation_component(
        "memory-pressure-recommendations",
        SmartCleanComponent::MemoryPressureRecommendations,
        SmartCleanScanner::SystemMetrics,
    ),
    recommendation_component(
        "login-item-recommendations",
        SmartCleanComponent::LoginItemRecommendations,
        SmartCleanScanner::LoginItemInventory,
    ),
    recommendation_component(
        "background-item-recommendations",
        SmartCleanComponent::BackgroundItemRecommendations,
        SmartCleanScanner::BackgroundItemInventory,
    ),
];

/// Truthful terminal for one component scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComponentStatus {
    Completed,
    Partial,
    Cancelled,
    PermissionRequired,
    Protected,
    Unsupported,
    Failed,
}

/// Closed reasons why a component could not inspect all intended objects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionIssue {
    UserGrantRequired,
    StaleGrant,
    AccessDenied,
    ReadOnlyVolume,
    VolumeUnavailable,
}

/// Closed non-fatal facts surfaced by a component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmartCleanWarning {
    EnumerationIncomplete,
    ResultLimitReached,
    MetricUnavailable,
    ProtectedItemSkipped,
}

/// Memory and swap facts sampled without performing an optimization action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryPressureMetrics {
    total_memory_bytes: u64,
    used_memory_bytes: u64,
    swap_used_bytes: u64,
}

impl MemoryPressureMetrics {
    pub fn new(total_memory_bytes: u64, used_memory_bytes: u64, swap_used_bytes: u64) -> Self {
        Self {
            total_memory_bytes,
            used_memory_bytes,
            swap_used_bytes,
        }
    }
}

/// Coarse recommendation level derived from current memory usage. It does not
/// claim that RAM was reclaimed or that a private macOS pressure API was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryPressureLevel {
    Normal,
    Elevated,
    High,
    Critical,
    Unavailable,
}

/// Safe presentation facts plus the shared component terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryPressureAssessment {
    level: MemoryPressureLevel,
    memory_usage_percent: Option<u8>,
    swap_used_bytes: Option<u64>,
    result: SmartCleanComponentResult,
}

impl MemoryPressureAssessment {
    pub fn level(&self) -> MemoryPressureLevel {
        self.level
    }

    pub fn memory_usage_percent(&self) -> Option<u8> {
        self.memory_usage_percent
    }

    pub fn swap_used_bytes(&self) -> Option<u64> {
        self.swap_used_bytes
    }

    pub fn result(&self) -> &SmartCleanComponentResult {
        &self.result
    }
}

/// Read-only App Store memory recommendation provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryPressureEvaluator {
    elevated_percent: u8,
    high_percent: u8,
    critical_percent: u8,
}

impl Default for MemoryPressureEvaluator {
    fn default() -> Self {
        Self {
            elevated_percent: crate::MEMORY_THRESHOLD_LOW as u8,
            high_percent: crate::MEMORY_THRESHOLD_HIGH as u8,
            critical_percent: crate::MEMORY_THRESHOLD_CRITICAL as u8,
        }
    }
}

impl MemoryPressureEvaluator {
    /// Sample the host using public `sysinfo` metrics and return recommendation
    /// truth only. No process, cache, or memory mutation is attempted.
    pub fn evaluate_system<C>(&self, mut is_cancelled: C) -> MemoryPressureAssessment
    where
        C: FnMut() -> bool,
    {
        if is_cancelled() {
            return Self::cancelled_assessment();
        }

        let mut system = sysinfo::System::new();
        system.refresh_memory();
        let metrics = (system.total_memory() > 0).then(|| {
            MemoryPressureMetrics::new(
                system.total_memory(),
                system.used_memory(),
                system.used_swap(),
            )
        });
        self.evaluate_after_precheck(metrics, is_cancelled)
    }

    /// Evaluate injected metrics for deterministic callers and tests.
    pub fn evaluate<C>(
        &self,
        metrics: Option<MemoryPressureMetrics>,
        mut is_cancelled: C,
    ) -> MemoryPressureAssessment
    where
        C: FnMut() -> bool,
    {
        if is_cancelled() {
            return Self::cancelled_assessment();
        }
        self.evaluate_after_precheck(metrics, is_cancelled)
    }

    fn evaluate_after_precheck<C>(
        &self,
        metrics: Option<MemoryPressureMetrics>,
        mut is_cancelled: C,
    ) -> MemoryPressureAssessment
    where
        C: FnMut() -> bool,
    {
        let Some(metrics) = metrics.filter(|metrics| {
            metrics.total_memory_bytes > 0
                && metrics.used_memory_bytes <= metrics.total_memory_bytes
        }) else {
            return MemoryPressureAssessment {
                level: MemoryPressureLevel::Unavailable,
                memory_usage_percent: None,
                swap_used_bytes: None,
                result: SmartCleanComponentResult::partial(
                    SmartCleanComponent::MemoryPressureRecommendations,
                    0,
                    1,
                    0,
                    0,
                    Vec::new(),
                    vec![SmartCleanWarning::MetricUnavailable],
                ),
            };
        };

        if is_cancelled() {
            return Self::cancelled_assessment();
        }

        let usage = (metrics.used_memory_bytes as f64 / metrics.total_memory_bytes as f64) * 100.0;
        let rounded_usage = usage.round().clamp(0.0, 100.0) as u8;
        let level = if rounded_usage >= self.critical_percent {
            MemoryPressureLevel::Critical
        } else if rounded_usage >= self.high_percent {
            MemoryPressureLevel::High
        } else if rounded_usage >= self.elevated_percent {
            MemoryPressureLevel::Elevated
        } else {
            MemoryPressureLevel::Normal
        };
        let recommendation_count = u64::from(level != MemoryPressureLevel::Normal);

        MemoryPressureAssessment {
            level,
            memory_usage_percent: Some(rounded_usage),
            swap_used_bytes: Some(metrics.swap_used_bytes),
            result: SmartCleanComponentResult::completed(
                SmartCleanComponent::MemoryPressureRecommendations,
                1,
                recommendation_count,
                0,
            ),
        }
    }

    fn cancelled_assessment() -> MemoryPressureAssessment {
        MemoryPressureAssessment {
            level: MemoryPressureLevel::Unavailable,
            memory_usage_percent: None,
            swap_used_bytes: None,
            result: SmartCleanComponentResult::cancelled_before_start(
                SmartCleanComponent::MemoryPressureRecommendations,
            ),
        }
    }
}

/// Access truth supplied by the engine after it resolves any selected-root
/// authority. This is orchestration state, not a filesystem capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComponentAccess {
    Ready,
    PermissionRequired(PermissionIssue),
}

/// One ordered component invocation in a Smart Clean scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SmartCleanPlanEntry {
    component: SmartCleanComponent,
    access: ComponentAccess,
}

impl SmartCleanPlanEntry {
    pub fn new(component: SmartCleanComponent, access: ComponentAccess) -> Self {
        Self { component, access }
    }

    pub fn component(self) -> SmartCleanComponent {
        self.component
    }

    pub fn access(self) -> ComponentAccess {
        self.access
    }
}

/// One component's confirmed facts. `None` is distinct from a confirmed zero
/// and is mandatory when the component could not access its root at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmartCleanComponentResult {
    component: SmartCleanComponent,
    status: ComponentStatus,
    scanned_count: u64,
    skipped_count: u64,
    confirmed_item_count: u64,
    confirmed_reclaimable_bytes: Option<u64>,
    permission_issues: Vec<PermissionIssue>,
    warnings: Vec<SmartCleanWarning>,
}

impl SmartCleanComponentResult {
    pub fn completed(
        component: SmartCleanComponent,
        scanned_count: u64,
        confirmed_item_count: u64,
        confirmed_reclaimable_bytes: u64,
    ) -> Self {
        Self {
            component,
            status: ComponentStatus::Completed,
            scanned_count,
            skipped_count: 0,
            confirmed_item_count,
            confirmed_reclaimable_bytes: Some(confirmed_reclaimable_bytes),
            permission_issues: Vec::new(),
            warnings: Vec::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn partial(
        component: SmartCleanComponent,
        scanned_count: u64,
        skipped_count: u64,
        confirmed_item_count: u64,
        confirmed_reclaimable_bytes: u64,
        permission_issues: Vec<PermissionIssue>,
        warnings: Vec<SmartCleanWarning>,
    ) -> Self {
        Self {
            component,
            status: ComponentStatus::Partial,
            scanned_count,
            skipped_count,
            confirmed_item_count,
            confirmed_reclaimable_bytes: Some(confirmed_reclaimable_bytes),
            permission_issues,
            warnings,
        }
    }

    pub fn cancelled(
        component: SmartCleanComponent,
        scanned_count: u64,
        confirmed_item_count: u64,
        confirmed_reclaimable_bytes: u64,
    ) -> Self {
        Self {
            component,
            status: ComponentStatus::Cancelled,
            scanned_count,
            skipped_count: 0,
            confirmed_item_count,
            confirmed_reclaimable_bytes: Some(confirmed_reclaimable_bytes),
            permission_issues: Vec::new(),
            warnings: Vec::new(),
        }
    }

    fn cancelled_before_start(component: SmartCleanComponent) -> Self {
        Self {
            component,
            status: ComponentStatus::Cancelled,
            scanned_count: 0,
            skipped_count: 0,
            confirmed_item_count: 0,
            confirmed_reclaimable_bytes: None,
            permission_issues: Vec::new(),
            warnings: Vec::new(),
        }
    }

    pub fn permission_required(component: SmartCleanComponent, issue: PermissionIssue) -> Self {
        Self {
            component,
            status: ComponentStatus::PermissionRequired,
            scanned_count: 0,
            skipped_count: 0,
            confirmed_item_count: 0,
            confirmed_reclaimable_bytes: None,
            permission_issues: vec![issue],
            warnings: Vec::new(),
        }
    }

    pub fn component(&self) -> SmartCleanComponent {
        self.component
    }

    pub fn status(&self) -> ComponentStatus {
        self.status
    }

    pub fn scanned_count(&self) -> u64 {
        self.scanned_count
    }

    pub fn skipped_count(&self) -> u64 {
        self.skipped_count
    }

    pub fn confirmed_item_count(&self) -> u64 {
        self.confirmed_item_count
    }

    pub fn confirmed_reclaimable_bytes(&self) -> Option<u64> {
        self.confirmed_reclaimable_bytes
    }

    pub fn permission_issues(&self) -> &[PermissionIssue] {
        &self.permission_issues
    }

    pub fn warnings(&self) -> &[SmartCleanWarning] {
        &self.warnings
    }
}

/// Aggregate terminal for an App Store Smart Clean scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmartCleanOverallStatus {
    Completed,
    Partial,
    Cancelled,
    Failed,
}

/// A report built only from component-confirmed facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmartCleanReport {
    status: SmartCleanOverallStatus,
    component_results: Vec<SmartCleanComponentResult>,
    confirmed_reclaimable_bytes: u64,
    confirmed_item_count: u64,
    unknown_reclaimable_components: u64,
}

impl SmartCleanReport {
    pub fn status(&self) -> SmartCleanOverallStatus {
        self.status
    }

    pub fn component_results(&self) -> &[SmartCleanComponentResult] {
        &self.component_results
    }

    pub fn confirmed_reclaimable_bytes(&self) -> u64 {
        self.confirmed_reclaimable_bytes
    }

    pub fn confirmed_item_count(&self) -> u64 {
        self.confirmed_item_count
    }

    pub fn unknown_reclaimable_components(&self) -> u64 {
        self.unknown_reclaimable_components
    }
}

/// Contract errors are programmer/configuration failures, not scan terminals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmartCleanContractError {
    EmptyResults,
    DuplicateComponent(SmartCleanComponent),
    ArithmeticOverflow(SmartCleanComponent),
    InvalidAccessState(SmartCleanComponent),
    MismatchedComponent {
        expected: SmartCleanComponent,
        actual: SmartCleanComponent,
    },
}

impl SmartCleanContractError {
    pub fn component(self) -> Option<SmartCleanComponent> {
        match self {
            Self::EmptyResults => None,
            Self::DuplicateComponent(component)
            | Self::ArithmeticOverflow(component)
            | Self::InvalidAccessState(component) => Some(component),
            Self::MismatchedComponent { expected, .. } => Some(expected),
        }
    }
}

/// Aggregates closed component results without executing a legacy scan.
pub struct SmartCleanCoordinator;

impl SmartCleanCoordinator {
    /// Execute an ordered plan. The caller supplies component implementations,
    /// while this boundary owns permission/cancellation truth and aggregation.
    pub fn run<S, C>(
        plan: &[SmartCleanPlanEntry],
        mut scan: S,
        mut is_cancelled: C,
    ) -> Result<SmartCleanReport, SmartCleanContractError>
    where
        S: FnMut(SmartCleanComponent) -> SmartCleanComponentResult,
        C: FnMut() -> bool,
    {
        if plan.is_empty() {
            return Err(SmartCleanContractError::EmptyResults);
        }

        let mut results = Vec::with_capacity(plan.len());
        let mut cancelled = false;

        for entry in plan {
            cancelled |= is_cancelled();
            if cancelled {
                results.push(SmartCleanComponentResult::cancelled_before_start(
                    entry.component,
                ));
                continue;
            }

            match entry.access {
                ComponentAccess::Ready => {
                    let result = scan(entry.component);
                    if result.component != entry.component {
                        return Err(SmartCleanContractError::MismatchedComponent {
                            expected: entry.component,
                            actual: result.component,
                        });
                    }
                    results.push(result);
                }
                ComponentAccess::PermissionRequired(issue) => {
                    let definition = SMART_CLEAN_COMPONENTS
                        .iter()
                        .find(|definition| definition.component == entry.component)
                        .expect("closed Smart Clean component must have a definition");
                    if !definition.requires_user_grant {
                        return Err(SmartCleanContractError::InvalidAccessState(entry.component));
                    }
                    results.push(SmartCleanComponentResult::permission_required(
                        entry.component,
                        issue,
                    ));
                }
            }
        }

        Self::summarize(results)
    }

    pub fn summarize(
        component_results: Vec<SmartCleanComponentResult>,
    ) -> Result<SmartCleanReport, SmartCleanContractError> {
        if component_results.is_empty() {
            return Err(SmartCleanContractError::EmptyResults);
        }

        let mut seen = HashSet::with_capacity(component_results.len());
        let mut confirmed_reclaimable_bytes = 0_u64;
        let mut confirmed_item_count = 0_u64;
        let mut unknown_reclaimable_components = 0_u64;

        for result in &component_results {
            if !seen.insert(result.component) {
                return Err(SmartCleanContractError::DuplicateComponent(
                    result.component,
                ));
            }

            confirmed_item_count = confirmed_item_count
                .checked_add(result.confirmed_item_count)
                .ok_or(SmartCleanContractError::ArithmeticOverflow(
                    result.component,
                ))?;

            if let Some(bytes) = result.confirmed_reclaimable_bytes {
                confirmed_reclaimable_bytes =
                    confirmed_reclaimable_bytes.checked_add(bytes).ok_or(
                        SmartCleanContractError::ArithmeticOverflow(result.component),
                    )?;
            } else {
                unknown_reclaimable_components += 1;
            }
        }

        let status = if component_results
            .iter()
            .any(|result| result.status == ComponentStatus::Cancelled)
        {
            SmartCleanOverallStatus::Cancelled
        } else if component_results
            .iter()
            .all(|result| result.status == ComponentStatus::Completed)
        {
            SmartCleanOverallStatus::Completed
        } else if component_results
            .iter()
            .all(|result| result.status == ComponentStatus::Failed)
        {
            SmartCleanOverallStatus::Failed
        } else {
            SmartCleanOverallStatus::Partial
        };

        Ok(SmartCleanReport {
            status,
            component_results,
            confirmed_reclaimable_bytes,
            confirmed_item_count,
            unknown_reclaimable_components,
        })
    }
}
