use crate::smart_clean::{
    ComponentAccess, ComponentStatus, MemoryPressureEvaluator, MemoryPressureLevel,
    MemoryPressureMetrics, PermissionIssue, SmartCleanComponent, SmartCleanComponentResult,
    SmartCleanCoordinator, SmartCleanOverallStatus, SmartCleanPlanEntry, SmartCleanRemover,
    SmartCleanRootRequirement, SmartCleanSafety, SmartCleanWarning, SMART_CLEAN_COMPONENTS,
};
use std::cell::Cell;

#[test]
fn app_store_component_catalog_has_closed_roots_and_no_permanent_remover() {
    assert_eq!(SMART_CLEAN_COMPONENTS.len(), 10);

    let mut identifiers = SMART_CLEAN_COMPONENTS
        .iter()
        .map(|definition| definition.identifier)
        .collect::<Vec<_>>();
    identifiers.sort_unstable();
    identifiers.dedup();
    assert_eq!(identifiers.len(), SMART_CLEAN_COMPONENTS.len());

    for definition in SMART_CLEAN_COMPONENTS {
        match definition.safety {
            SmartCleanSafety::RecommendationOnly => {
                assert_eq!(definition.remover, SmartCleanRemover::None);
            }
            SmartCleanSafety::ReviewThenTrash => {
                assert_eq!(definition.remover, SmartCleanRemover::Trash);
                assert_eq!(
                    definition.root,
                    SmartCleanRootRequirement::UserSelectedFolder
                );
                assert!(definition.requires_user_grant);
            }
        }
    }
}

#[test]
fn no_grant_remains_partial_while_permission_free_recommendations_stay_useful() {
    let report = SmartCleanCoordinator::summarize(vec![
        SmartCleanComponentResult::permission_required(
            SmartCleanComponent::UserCache,
            PermissionIssue::UserGrantRequired,
        ),
        SmartCleanComponentResult::completed(
            SmartCleanComponent::MemoryPressureRecommendations,
            1,
            2,
            0,
        ),
    ])
    .expect("truthful component results should aggregate");

    assert_eq!(report.status(), SmartCleanOverallStatus::Partial);
    assert_eq!(report.confirmed_reclaimable_bytes(), 0);
    assert_eq!(report.unknown_reclaimable_components(), 1);
    assert_eq!(
        report.component_results()[0].status(),
        ComponentStatus::PermissionRequired
    );
    assert_eq!(
        report.component_results()[0].confirmed_reclaimable_bytes(),
        None
    );
    assert_eq!(
        report.component_results()[1].status(),
        ComponentStatus::Completed
    );
    assert_eq!(report.component_results()[1].confirmed_item_count(), 2);
}

#[test]
fn partial_and_cancelled_components_preserve_confirmed_facts_without_success() {
    let report = SmartCleanCoordinator::summarize(vec![
        SmartCleanComponentResult::partial(
            SmartCleanComponent::DuplicateDownloads,
            8,
            2,
            2,
            4_096,
            vec![PermissionIssue::AccessDenied],
            vec![SmartCleanWarning::EnumerationIncomplete],
        ),
        SmartCleanComponentResult::cancelled(SmartCleanComponent::DownloadsClutter, 4, 1, 2_048),
    ])
    .expect("partial and cancelled facts should aggregate");

    assert_eq!(report.status(), SmartCleanOverallStatus::Cancelled);
    assert_eq!(report.confirmed_reclaimable_bytes(), 6_144);
    assert_eq!(report.confirmed_item_count(), 3);
    assert_eq!(
        report.component_results()[0].status(),
        ComponentStatus::Partial
    );
    assert_eq!(
        report.component_results()[1].status(),
        ComponentStatus::Cancelled
    );
}

#[test]
fn duplicate_component_results_are_rejected_instead_of_double_counted() {
    let error = SmartCleanCoordinator::summarize(vec![
        SmartCleanComponentResult::completed(SmartCleanComponent::Trash, 1, 1, 100),
        SmartCleanComponentResult::completed(SmartCleanComponent::Trash, 1, 1, 100),
    ])
    .expect_err("one component must not be counted twice");

    assert_eq!(error.component(), Some(SmartCleanComponent::Trash));
}

#[test]
fn execution_skips_missing_grants_but_runs_permission_free_components() {
    let plan = vec![
        SmartCleanPlanEntry::new(
            SmartCleanComponent::UserCache,
            ComponentAccess::PermissionRequired(PermissionIssue::UserGrantRequired),
        ),
        SmartCleanPlanEntry::new(
            SmartCleanComponent::MemoryPressureRecommendations,
            ComponentAccess::Ready,
        ),
    ];
    let mut invoked = Vec::new();

    let report = SmartCleanCoordinator::run(
        &plan,
        |component| {
            invoked.push(component);
            SmartCleanComponentResult::completed(component, 1, 1, 0)
        },
        || false,
    )
    .expect("valid plan should execute");

    assert_eq!(
        invoked,
        vec![SmartCleanComponent::MemoryPressureRecommendations]
    );
    assert_eq!(report.status(), SmartCleanOverallStatus::Partial);
    assert_eq!(
        report.component_results()[0].permission_issues(),
        &[PermissionIssue::UserGrantRequired]
    );
}

#[test]
fn cancellation_does_not_turn_unstarted_components_into_confirmed_zeroes() {
    let plan = vec![
        SmartCleanPlanEntry::new(
            SmartCleanComponent::MemoryPressureRecommendations,
            ComponentAccess::Ready,
        ),
        SmartCleanPlanEntry::new(
            SmartCleanComponent::LoginItemRecommendations,
            ComponentAccess::Ready,
        ),
    ];
    let invocation_count = Cell::new(0_u64);

    let report = SmartCleanCoordinator::run(
        &plan,
        |component| {
            invocation_count.set(invocation_count.get() + 1);
            SmartCleanComponentResult::completed(component, 1, 2, 0)
        },
        || invocation_count.get() == 1,
    )
    .expect("cancelled plan should return truthful partial facts");

    assert_eq!(invocation_count.get(), 1);
    assert_eq!(report.status(), SmartCleanOverallStatus::Cancelled);
    assert_eq!(report.confirmed_item_count(), 2);
    assert_eq!(report.unknown_reclaimable_components(), 1);
    assert_eq!(
        report.component_results()[1].status(),
        ComponentStatus::Cancelled
    );
    assert_eq!(
        report.component_results()[1].confirmed_reclaimable_bytes(),
        None
    );
}

#[test]
fn executor_cannot_return_facts_for_a_different_component() {
    let plan = vec![SmartCleanPlanEntry::new(
        SmartCleanComponent::UserLog,
        ComponentAccess::Ready,
    )];

    let error = SmartCleanCoordinator::run(
        &plan,
        |_| SmartCleanComponentResult::completed(SmartCleanComponent::Trash, 1, 1, 10),
        || false,
    )
    .expect_err("component identity must stay frozen through execution");

    assert_eq!(error.component(), Some(SmartCleanComponent::UserLog));
}

#[test]
fn memory_pressure_provider_is_recommendation_only_and_claims_no_reclaimed_bytes() {
    let assessment = MemoryPressureEvaluator::default().evaluate(
        Some(MemoryPressureMetrics::new(
            16 * 1024 * 1024 * 1024,
            15 * 1024 * 1024 * 1024,
            2 * 1024 * 1024 * 1024,
        )),
        || false,
    );

    assert_eq!(assessment.level(), MemoryPressureLevel::Critical);
    assert_eq!(assessment.memory_usage_percent(), Some(94));
    assert_eq!(assessment.swap_used_bytes(), Some(2 * 1024 * 1024 * 1024));
    assert_eq!(assessment.result().status(), ComponentStatus::Completed);
    assert_eq!(assessment.result().confirmed_item_count(), 1);
    assert_eq!(assessment.result().confirmed_reclaimable_bytes(), Some(0));
}

#[test]
fn missing_memory_metrics_are_partial_instead_of_a_healthy_zero() {
    let assessment = MemoryPressureEvaluator::default().evaluate(None, || false);

    assert_eq!(assessment.level(), MemoryPressureLevel::Unavailable);
    assert_eq!(assessment.memory_usage_percent(), None);
    assert_eq!(assessment.result().status(), ComponentStatus::Partial);
    assert_eq!(
        assessment.result().warnings(),
        &[SmartCleanWarning::MetricUnavailable]
    );
}

#[test]
fn pre_cancelled_memory_evaluation_does_not_publish_sampled_facts() {
    let assessment = MemoryPressureEvaluator::default()
        .evaluate(Some(MemoryPressureMetrics::new(1_000, 500, 100)), || true);

    assert_eq!(assessment.level(), MemoryPressureLevel::Unavailable);
    assert_eq!(assessment.result().status(), ComponentStatus::Cancelled);
    assert_eq!(assessment.result().confirmed_reclaimable_bytes(), None);
}
