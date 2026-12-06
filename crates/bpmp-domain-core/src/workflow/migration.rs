//! Deterministic process instance migration inspired by Flowable's `ProcessMigrationService`.
//!
//! Validates that every active wait state, execution scope, multi-instance activity,
//! child workflow, pending gateway join, ad-hoc subprocess, and boundary subscription
//! maps cleanly to a compatible node in the target WIR version, then emits a single
//! atomic [`DomainEvent::ProcessInstanceMigrated`] event that replays deterministically.

use std::collections::{BTreeMap, BTreeSet};

use super::errors::DomainError;
use super::types::{
    BoundaryTrigger, DomainEvent, InstanceState, Lifecycle, MigratedBoundarySubscription,
    MigrationValidationIssue, MigrationValidationReport, Node, ProcessMigrationPlan,
    WorkflowDefinition,
};

/// Validates a process instance migration plan against source and target definitions
/// and the live [`InstanceState`] without mutating state.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn validate_migration_plan(
    source: &WorkflowDefinition,
    target: &WorkflowDefinition,
    state: &InstanceState,
    plan: &ProcessMigrationPlan,
) -> MigrationValidationReport {
    let mut issues = Vec::new();
    let mut resolved_mappings = BTreeMap::new();

    if source.tenant_id != target.tenant_id {
        issues.push(MigrationValidationIssue {
            code: "TENANT_MISMATCH".into(),
            node_id: None,
            detail: format!(
                "source tenant {} differs from target tenant {}",
                source.tenant_id, target.tenant_id
            ),
        });
    }
    if source.project_id != target.project_id {
        issues.push(MigrationValidationIssue {
            code: "PROJECT_MISMATCH".into(),
            node_id: None,
            detail: format!(
                "source project {:?} differs from target project {:?}",
                source.project_id.as_ref().map(crate::ProjectId::as_str),
                target.project_id.as_ref().map(crate::ProjectId::as_str)
            ),
        });
    }
    if source.workflow_type != target.workflow_type {
        issues.push(MigrationValidationIssue {
            code: "WORKFLOW_TYPE_MISMATCH".into(),
            node_id: None,
            detail: format!(
                "source workflow_type {} differs from target workflow_type {}",
                source.workflow_type, target.workflow_type
            ),
        });
    }
    if target.workflow_version != plan.target_workflow_version {
        issues.push(MigrationValidationIssue {
            code: "TARGET_VERSION_MISMATCH".into(),
            node_id: None,
            detail: format!(
                "plan target version {} does not match target definition version {}",
                plan.target_workflow_version, target.workflow_version
            ),
        });
    }

    match &state.lifecycle {
        Lifecycle::Active { .. } | Lifecycle::Suspended { .. } => {}
        other => {
            issues.push(MigrationValidationIssue {
                code: "INVALID_LIFECYCLE".into(),
                node_id: None,
                detail: format!("instance lifecycle {other:?} cannot be migrated"),
            });
            return MigrationValidationReport {
                valid: false,
                issues,
                resolved_mappings,
            };
        }
    }

    // Validate all explicit mappings point to valid source & target nodes.
    for (from_id, to_id) in &plan.activity_mappings {
        if source.node(from_id).is_err() {
            issues.push(MigrationValidationIssue {
                code: "UNKNOWN_SOURCE_NODE".into(),
                node_id: Some(from_id.clone()),
                detail: format!("mapped source node {from_id} does not exist in source version"),
            });
        }
        if target.node(to_id).is_err() {
            issues.push(MigrationValidationIssue {
                code: "UNKNOWN_TARGET_NODE".into(),
                node_id: Some(to_id.clone()),
                detail: format!("mapped target node {to_id} does not exist in target version"),
            });
        }
    }

    // Collect every active node that must be mapped to a compatible target node.
    let mut active_nodes = BTreeSet::new();
    active_nodes.extend(state.active_tokens.keys().cloned());
    active_nodes.extend(state.active_multi_instances.keys().cloned());
    active_nodes.extend(state.active_child_workflows.keys().cloned());
    active_nodes.extend(state.active_ad_hoc_subprocesses.keys().cloned());
    for sub in state.active_boundary_subscriptions.values() {
        if sub.attached_node_id != source.start_node {
            active_nodes.insert(sub.attached_node_id.clone());
        }
    }
    for scope in state.active_scopes.values() {
        if !scope.retained_for_compensation {
            active_nodes.insert(scope.scope_node_id.clone());
        }
    }

    for from_id in &active_nodes {
        let to_id = plan
            .activity_mappings
            .get(from_id)
            .cloned()
            .unwrap_or_else(|| from_id.clone());
        resolved_mappings.insert(from_id.clone(), to_id.clone());

        let Ok(src_node) = source.node(from_id) else {
            issues.push(MigrationValidationIssue {
                code: "ACTIVE_NODE_MISSING_IN_SOURCE".into(),
                node_id: Some(from_id.clone()),
                detail: format!("active node {from_id} is not present in source definition"),
            });
            continue;
        };
        let Ok(dst_node) = target.node(&to_id) else {
            issues.push(MigrationValidationIssue {
                code: "ACTIVE_NODE_MISSING_IN_TARGET".into(),
                node_id: Some(from_id.clone()),
                detail: format!(
                    "active node {from_id} maps to {to_id} which does not exist in target definition"
                ),
            });
            continue;
        };
        if !nodes_migration_compatible(src_node, dst_node) {
            issues.push(MigrationValidationIssue {
                code: "INCOMPATIBLE_NODE_KIND".into(),
                node_id: Some(from_id.clone()),
                detail: format!(
                    "active node {from_id} cannot migrate to {to_id} due to incompatible BPMN node kind"
                ),
            });
            continue;
        }
        if let Some(active_mi) = state.active_multi_instances.get(from_id) {
            let dst_mi = target
                .node_execution_metadata(&to_id)
                .and_then(|meta| meta.multi_instance.as_ref());
            if dst_mi.is_none_or(|spec| spec.mode != active_mi.mode) {
                issues.push(MigrationValidationIssue {
                    code: "INCOMPATIBLE_MULTI_INSTANCE".into(),
                    node_id: Some(from_id.clone()),
                    detail: format!(
                        "active multi-instance node {from_id} requires matching multi-instance mode on target {to_id}"
                    ),
                });
            }
        }
        // Verify scope containment compatibility.
        if let Some(dst_owner) = target.owner_scope_id(&to_id) {
            let expected_src_owner = source.owner_scope_id(from_id);
            let mapped_owner_matches = expected_src_owner.is_some_and(|src_owner| {
                plan.activity_mappings
                    .get(src_owner)
                    .unwrap_or(src_owner)
                    == dst_owner
            });
            if !mapped_owner_matches {
                issues.push(MigrationValidationIssue {
                    code: "SCOPE_CONTAINMENT_MISMATCH".into(),
                    node_id: Some(from_id.clone()),
                    detail: format!(
                        "target node {to_id} resides in scope {dst_owner} which does not match mapped source scope"
                    ),
                });
            }
        }
    }

    // Validate pending gateway joins map to compatible joins.
    for join_id in state.pending_gateway_joins.keys() {
        let to_id = plan
            .activity_mappings
            .get(join_id)
            .cloned()
            .unwrap_or_else(|| join_id.clone());
        resolved_mappings.insert(join_id.clone(), to_id.clone());
        match (source.node(join_id), target.node(&to_id)) {
            (Ok(src), Ok(dst)) if nodes_migration_compatible(src, dst) => {}
            _ => {
                issues.push(MigrationValidationIssue {
                    code: "INCOMPATIBLE_GATEWAY_JOIN".into(),
                    node_id: Some(join_id.clone()),
                    detail: format!(
                        "pending gateway join {join_id} does not map to a compatible join {to_id}"
                    ),
                });
            }
        }
    }

    // If not updating boundary subscriptions, verify all existing attached boundary events still exist in target.
    if !plan.update_boundary_subscriptions {
        for (boundary_id, sub) in &state.active_boundary_subscriptions {
            if sub.attached_node_id == source.start_node {
                continue;
            }
            let mapped_attached = resolved_mappings
                .get(&sub.attached_node_id)
                .unwrap_or(&sub.attached_node_id);
            let exists_in_target = target
                .boundary_events(mapped_attached)
                .iter()
                .any(|b| b.id == *boundary_id)
                || target.node(boundary_id).is_ok();
            if !exists_in_target {
                issues.push(MigrationValidationIssue {
                    code: "BOUNDARY_SUBSCRIPTION_MISSING_IN_TARGET".into(),
                    node_id: Some(boundary_id.clone()),
                    detail: format!(
                        "boundary subscription {boundary_id} on {mapped_attached} is missing in target; set update_boundary_subscriptions=true to re-arm"
                    ),
                });
            }
        }
    }

    MigrationValidationReport {
        valid: issues.is_empty(),
        issues,
        resolved_mappings,
    }
}

/// Validates and produces the deterministic [`DomainEvent::ProcessInstanceMigrated`] event
/// for migrating a live workflow instance from `source` to `target`.
///
/// # Errors
///
/// Returns [`DomainError::MigrationValidationFailed`] when any compatibility check fails.
pub fn decide_migration(
    source: &WorkflowDefinition,
    target: &WorkflowDefinition,
    state: &InstanceState,
    plan: &ProcessMigrationPlan,
    occurred_at_epoch_ms: u64,
) -> Result<Vec<DomainEvent>, DomainError> {
    let report = validate_migration_plan(source, target, state, plan);
    if !report.valid {
        let summary = report
            .issues
            .iter()
            .map(|issue| format!("{}: {}", issue.code, issue.detail))
            .collect::<Vec<_>>()
            .join("; ");
        return Err(DomainError::MigrationValidationFailed(summary));
    }

    let mut disarmed_boundary_event_ids = Vec::new();
    let mut armed_boundary_events = Vec::new();

    if plan.update_boundary_subscriptions {
        // Disarm existing attached boundary events (and root event-subprocess subscriptions)
        // for active nodes that are not wait-state catch events themselves.
        for (boundary_id, sub) in &state.active_boundary_subscriptions {
            let is_wait_state_catch = boundary_id == &sub.attached_node_id
                && matches!(
                    source.node(boundary_id),
                    Ok(Node::IntermediateCatchEvent { .. } | Node::ReceiveTask { .. })
                );
            if !is_wait_state_catch {
                disarmed_boundary_event_ids.push(boundary_id.clone());
            }
        }
        disarmed_boundary_event_ids.sort();

        // Arm boundary events defined on mapped target active nodes.
        let mut armed_ids = BTreeSet::new();
        for to_id in report.resolved_mappings.values() {
            for boundary in target.boundary_events(to_id) {
                if armed_ids.insert(boundary.id.clone()) {
                    armed_boundary_events.push(MigratedBoundarySubscription {
                        boundary_event_id: boundary.id.clone(),
                        attached_node_id: to_id.clone(),
                        target_node_id: boundary.target.clone(),
                        cancel_activity: boundary.cancel_activity,
                        trigger: boundary.trigger.clone(),
                    });
                }
            }
        }
        // Re-arm root-level event subprocess subscriptions from the target definition.
        for (event_sub_id, interrupt_parent_scope, trigger) in
            target.event_subprocesses_for_scope(None)
        {
            if matches!(trigger, BoundaryTrigger::Error { .. } | BoundaryTrigger::Escalation { .. })
            {
                continue;
            }
            if armed_ids.insert(event_sub_id.clone()) {
                armed_boundary_events.push(MigratedBoundarySubscription {
                    boundary_event_id: event_sub_id.clone(),
                    attached_node_id: target.start_node.clone(),
                    target_node_id: event_sub_id.clone(),
                    cancel_activity: interrupt_parent_scope,
                    trigger: trigger.clone(),
                });
            }
        }
    }

    Ok(vec![DomainEvent::ProcessInstanceMigrated {
        from_workflow_version: source.workflow_version.clone(),
        to_workflow_version: target.workflow_version.clone(),
        applied_mappings: report.resolved_mappings,
        additional_variables: plan.additional_variables.clone(),
        disarmed_boundary_event_ids,
        armed_boundary_events,
        occurred_at_epoch_ms,
    }])
}

const fn nodes_migration_compatible(source: &Node, target: &Node) -> bool {
    matches!(
        (source, target),
        (Node::ServiceTask { .. }, Node::ServiceTask { .. })
            | (Node::UserTask { .. }, Node::UserTask { .. })
            | (Node::ScriptTask { .. }, Node::ScriptTask { .. })
            | (Node::ReceiveTask { .. }, Node::ReceiveTask { .. })
            | (Node::CallActivity { .. }, Node::CallActivity { .. })
            | (Node::SubProcess { .. }, Node::SubProcess { .. })
            | (Node::Transaction { .. }, Node::Transaction { .. })
            | (Node::EventSubProcess { .. }, Node::EventSubProcess { .. })
            | (Node::AdHocSubProcess { .. }, Node::AdHocSubProcess { .. })
            | (
                Node::IntermediateCatchEvent { .. },
                Node::IntermediateCatchEvent { .. }
            )
            | (Node::EventBasedGateway { .. }, Node::EventBasedGateway { .. })
            | (Node::ParallelJoin { .. }, Node::ParallelJoin { .. })
            | (Node::InclusiveJoin { .. }, Node::InclusiveJoin { .. })
    )
}
