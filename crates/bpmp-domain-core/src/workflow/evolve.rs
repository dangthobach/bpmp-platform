use std::collections::{BTreeMap, BTreeSet};

use crate::agenda::write_scoped_variable;
use crate::{NodeId, ScopeInstanceId};

use super::types::{
    ActiveAdHocSubProcess, ActiveBoundarySubscription, ActiveCase, ActiveChildWorkflow,
    ActiveExecutionScope, ActiveMultiInstance, CaseLifecycle, CasePlanItemKind, CasePlanItemState,
    CasePlanItemStatus, DomainEvent, InstanceState, Lifecycle, PendingGatewayJoin, WorkflowValue,
};

fn complete_active_token(active_tokens: &mut BTreeMap<NodeId, u32>, node_id: &NodeId) -> Lifecycle {
    if let Some(count) = active_tokens.get_mut(node_id) {
        *count = count.saturating_sub(1);
        if *count == 0 {
            active_tokens.remove(node_id);
        }
    }
    Lifecycle::Active {
        active_node: active_tokens
            .keys()
            .next()
            .cloned()
            .unwrap_or_else(|| node_id.clone()),
    }
}

#[allow(clippy::too_many_lines, clippy::missing_panics_doc)]
pub fn evolve(mut state: InstanceState, event: &DomainEvent) -> InstanceState {
    state.sequence = state.sequence.saturating_add(1);
    state.lifecycle = match event {
        DomainEvent::CaseActivated {
            case_id,
            case_model_id,
            stage_ids,
            milestone_ids,
            ..
        } => {
            let mut plan_items = BTreeMap::new();
            plan_items.extend(stage_ids.iter().cloned().map(|id| {
                (
                    id,
                    CasePlanItemState {
                        kind: CasePlanItemKind::Stage,
                        status: CasePlanItemStatus::Available,
                    },
                )
            }));
            plan_items.extend(milestone_ids.iter().cloned().map(|id| {
                (
                    id,
                    CasePlanItemState {
                        kind: CasePlanItemKind::Milestone,
                        status: CasePlanItemStatus::Available,
                    },
                )
            }));
            state.active_cases.insert(
                case_id.clone(),
                ActiveCase {
                    model_id: case_model_id.clone(),
                    lifecycle: CaseLifecycle::Active,
                    satisfied_sentries: BTreeSet::new(),
                    plan_items,
                },
            );
            state.lifecycle.clone()
        }
        DomainEvent::CaseSentrySatisfied {
            case_id, sentry_id, ..
        } => {
            if let Some(active) = state.active_cases.get_mut(case_id) {
                active.satisfied_sentries.insert(sentry_id.clone());
            }
            state.lifecycle.clone()
        }
        DomainEvent::CasePlanItemTransitioned {
            case_id,
            plan_item_id,
            kind,
            status,
            ..
        } => {
            if let Some(active) = state.active_cases.get_mut(case_id) {
                active.plan_items.insert(
                    plan_item_id.clone(),
                    CasePlanItemState {
                        kind: *kind,
                        status: *status,
                    },
                );
            }
            state.lifecycle.clone()
        }
        DomainEvent::CaseCompleted { case_id, .. } => {
            if let Some(active) = state.active_cases.get_mut(case_id) {
                active.lifecycle = CaseLifecycle::Completed;
            }
            state.lifecycle.clone()
        }
        DomainEvent::WorkflowStarted {
            workflow_version,
            start_node_id,
            initial_variables,
            resource_branch_id,
            resource_branch_ancestry,
            organization_version,
            parent_instance_id,
            parent_node_id,
            root_instance_id,
            ..
        } => {
            state.current_workflow_version = Some(workflow_version.clone());
            state.variables.extend(initial_variables.clone());
            state.resource_branch_id.clone_from(resource_branch_id);
            state
                .resource_branch_ancestry
                .clone_from(resource_branch_ancestry);
            state.organization_version = *organization_version;
            state.parent_instance_id.clone_from(parent_instance_id);
            state.parent_node_id.clone_from(parent_node_id);
            state.root_instance_id.clone_from(root_instance_id);
            Lifecycle::Active {
                active_node: start_node_id.clone(),
            }
        }
        DomainEvent::ServiceTaskActivated { node_id, .. }
        | DomainEvent::UserTaskActivated { node_id, .. }
        | DomainEvent::ScriptTaskActivated { node_id, .. } => {
            let count = state.active_tokens.entry(node_id.clone()).or_default();
            *count = count.saturating_add(1);
            Lifecycle::Active {
                active_node: state
                    .active_tokens
                    .keys()
                    .next()
                    .cloned()
                    .unwrap_or_else(|| node_id.clone()),
            }
        }
        DomainEvent::ServiceTaskCompleted {
            node_id, outputs, ..
        }
        | DomainEvent::ScriptTaskCompleted {
            node_id, outputs, ..
        } => {
            state.variables.extend(outputs.clone());
            record_completed_activity_in_scopes(&mut state, node_id);
            complete_active_token(&mut state.active_tokens, node_id)
        }
        DomainEvent::UserTaskCompleted {
            node_id,
            decision,
            result_variable,
            outputs,
            ..
        } => {
            state.variables.insert(
                result_variable.clone(),
                WorkflowValue::String(decision.clone()),
            );
            state.variables.extend(outputs.clone());
            record_completed_activity_in_scopes(&mut state, node_id);
            complete_active_token(&mut state.active_tokens, node_id)
        }
        DomainEvent::UserTaskCancelled { node_id, .. } => {
            if let Some(count) = state.active_tokens.get_mut(node_id) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    state.active_tokens.remove(node_id);
                }
            }
            state.lifecycle.clone()
        }
        DomainEvent::DecisionTaskEvaluated { outputs, .. } => {
            state.variables.extend(outputs.clone());
            state.lifecycle.clone()
        }
        DomainEvent::GatewaySplitActivated {
            join_gateway_id,
            selected_targets,
            ..
        } => {
            if let Some(join_id) = join_gateway_id {
                state.pending_gateway_joins.insert(
                    join_id.clone(),
                    PendingGatewayJoin {
                        expected_tokens: u32::try_from(selected_targets.len()).unwrap_or(u32::MAX),
                        arrived_tokens: 0,
                    },
                );
            }
            state.lifecycle.clone()
        }
        DomainEvent::GatewayTokenArrived { gateway_id, .. } => {
            let join = state
                .pending_gateway_joins
                .entry(gateway_id.clone())
                .or_insert(PendingGatewayJoin {
                    expected_tokens: 0,
                    arrived_tokens: 0,
                });
            join.arrived_tokens = join.arrived_tokens.saturating_add(1);
            Lifecycle::Active {
                active_node: gateway_id.clone(),
            }
        }
        DomainEvent::GatewayJoined { gateway_id, .. } => {
            state.pending_gateway_joins.remove(gateway_id);
            Lifecycle::Active {
                active_node: gateway_id.clone(),
            }
        }
        DomainEvent::BoundaryEventArmed {
            boundary_event_id,
            attached_node_id,
            target_node_id,
            cancel_activity,
            trigger,
            occurred_at_epoch_ms,
        } => {
            state.active_boundary_subscriptions.insert(
                boundary_event_id.clone(),
                ActiveBoundarySubscription {
                    attached_node_id: attached_node_id.clone(),
                    target_node_id: target_node_id.clone(),
                    cancel_activity: *cancel_activity,
                    trigger: trigger.clone(),
                    armed_at_epoch_ms: *occurred_at_epoch_ms,
                },
            );
            state.lifecycle.clone()
        }
        DomainEvent::BoundaryEventsDisarmed {
            boundary_event_ids, ..
        } => {
            for boundary_event_id in boundary_event_ids {
                state
                    .active_boundary_subscriptions
                    .remove(boundary_event_id);
            }
            state.lifecycle.clone()
        }
        DomainEvent::MultiInstanceStarted {
            node_id,
            task_type,
            mode,
            total_instances,
            max_parallelism,
            item_variable,
            items,
            ..
        } => {
            state.active_multi_instances.insert(
                node_id.clone(),
                ActiveMultiInstance {
                    task_type: task_type.clone(),
                    mode: *mode,
                    total_instances: *total_instances,
                    next_iteration: 0,
                    max_parallelism: *max_parallelism,
                    item_variable: item_variable.clone(),
                    items: items.clone(),
                    active_iterations: BTreeSet::new(),
                    completed_iterations: BTreeSet::new(),
                    iteration_outputs: BTreeMap::new(),
                    iteration_scopes: BTreeMap::new(),
                },
            );
            Lifecycle::Active {
                active_node: node_id.clone(),
            }
        }
        DomainEvent::MultiInstanceIterationActivated {
            node_id,
            iteration,
            item,
            ..
        } => {
            let item_variable = if let Some(active) = state.active_multi_instances.get_mut(node_id)
            {
                active.active_iterations.insert(*iteration);
                active.next_iteration = active.next_iteration.max(iteration.saturating_add(1));
                active.item_variable.clone()
            } else {
                None
            };
            if let Ok(scope_id) = ScopeInstanceId::new(format!("{node_id}#mi-{iteration}")) {
                let mut local_variables = BTreeMap::new();
                local_variables.insert(
                    "loopCounter".to_owned(),
                    WorkflowValue::Integer(i64::from(*iteration)),
                );
                if let (Some(var_name), Some(val)) = (item_variable, item) {
                    local_variables.insert(var_name, val.clone());
                }
                if let Some(active) = state.active_multi_instances.get_mut(node_id) {
                    active.iteration_scopes.insert(*iteration, scope_id.clone());
                }
                state.active_scopes.insert(
                    scope_id,
                    ActiveExecutionScope {
                        scope_node_id: node_id.clone(),
                        start_node_id: node_id.clone(),
                        parent_scope_instance_id: None,
                        invocation: u64::from(*iteration).saturating_add(1),
                        local_variables,
                        iteration: Some(*iteration),
                        retained_for_compensation: false,
                        completed_activities: Vec::new(),
                    },
                );
            }
            Lifecycle::Active {
                active_node: node_id.clone(),
            }
        }
        DomainEvent::MultiInstanceIterationCompleted {
            node_id,
            iteration,
            outputs,
            ..
        } => {
            let iter_scope_id = if let Some(active) = state.active_multi_instances.get_mut(node_id)
            {
                active.active_iterations.remove(iteration);
                active.completed_iterations.insert(*iteration);
                if !outputs.is_empty() {
                    active
                        .iteration_outputs
                        .insert(*iteration, outputs.clone());
                }
                active.iteration_scopes.get(iteration).cloned()
            } else {
                None
            };
            if let Some(scope_id) = iter_scope_id
                && let Some(scope) = state.active_scopes.get_mut(&scope_id)
            {
                scope.local_variables.extend(outputs.clone());
                scope.retained_for_compensation = true;
            }
            Lifecycle::Active {
                active_node: node_id.clone(),
            }
        }
        DomainEvent::MultiInstanceCompleted { node_id, .. } => {
            if let Some(finished) = state.active_multi_instances.remove(node_id) {
                for (iter, scope_id) in finished.iteration_scopes {
                    if !finished.completed_iterations.contains(&iter) {
                        state.active_scopes.remove(&scope_id);
                    } else if let Some(scope) = state.active_scopes.get_mut(&scope_id) {
                        scope.retained_for_compensation = true;
                    }
                }
            }
            record_completed_activity_in_scopes(&mut state, node_id);
            Lifecycle::Active {
                active_node: node_id.clone(),
            }
        }
        DomainEvent::BoundaryEventTriggered {
            boundary_event_id,
            attached_node_id,
            target_node_id,
            cancel_activity,
            cancelled_task_tokens,
            ..
        } => {
            if *cancel_activity {
                let is_root_event_sub = boundary_event_id == target_node_id
                    && state
                        .active_scopes
                        .values()
                        .all(|scope| &scope.scope_node_id != attached_node_id);
                if is_root_event_sub {
                    state.active_tokens.clear();
                    state.pending_gateway_joins.clear();
                    state.active_multi_instances.clear();
                    state.active_boundary_subscriptions.clear();
                    state.active_child_workflows.clear();
                } else {
                    if let Some(cancelled_mi) = state.active_multi_instances.remove(attached_node_id)
                    {
                        for scope_id in cancelled_mi.iteration_scopes.values() {
                            state.active_scopes.remove(scope_id);
                        }
                    }
                    state.active_ad_hoc_subprocesses.remove(attached_node_id);
                    state
                        .active_boundary_subscriptions
                        .retain(|_, subscription| &subscription.attached_node_id != attached_node_id);
                    if let Some(count) = state.active_tokens.get_mut(attached_node_id) {
                        *count = count.saturating_sub(*cancelled_task_tokens);
                        if *count == 0 {
                            state.active_tokens.remove(attached_node_id);
                        }
                    }
                }
            }
            Lifecycle::Active {
                active_node: target_node_id.clone(),
            }
        }
        DomainEvent::ScopeEntered {
            scope_instance_id,
            scope_node_id,
            start_node_id,
            parent_scope_instance_id,
            invocation,
            ..
        } => {
            state.scope_invocation_counts.insert(
                scope_node_id.clone(),
                state
                    .scope_invocation_counts
                    .get(scope_node_id)
                    .copied()
                    .unwrap_or_default()
                    .max(*invocation),
            );
            state.active_scopes.insert(
                scope_instance_id.clone(),
                ActiveExecutionScope {
                    scope_node_id: scope_node_id.clone(),
                    start_node_id: start_node_id.clone(),
                    parent_scope_instance_id: parent_scope_instance_id.clone(),
                    invocation: *invocation,
                    local_variables: BTreeMap::new(),
                    iteration: None,
                    retained_for_compensation: false,
                    completed_activities: Vec::new(),
                },
            );
            Lifecycle::Active {
                active_node: start_node_id.clone(),
            }
        }
        DomainEvent::ScopeCompleted {
            scope_instance_id,
            scope_node_id,
            ..
        }
        | DomainEvent::ScopeCancelled {
            scope_instance_id,
            scope_node_id,
            ..
        } => {
            state.active_scopes.remove(scope_instance_id);
            Lifecycle::Active {
                active_node: scope_node_id.clone(),
            }
        }
        DomainEvent::WorkflowSuspended { .. } => {
            let active_node = match &state.lifecycle {
                Lifecycle::Active { active_node } | Lifecycle::Suspended { active_node } => {
                    active_node.clone()
                }
                _ => state
                    .active_tokens
                    .keys()
                    .next()
                    .cloned()
                    .unwrap_or_else(|| NodeId::new("suspended").expect("valid fallback node id")),
            };
            Lifecycle::Suspended { active_node }
        }
        DomainEvent::WorkflowResumed { .. } => {
            let active_node = match &state.lifecycle {
                Lifecycle::Suspended { active_node } | Lifecycle::Active { active_node } => {
                    active_node.clone()
                }
                _ => state
                    .active_tokens
                    .keys()
                    .next()
                    .cloned()
                    .unwrap_or_else(|| NodeId::new("resumed").expect("valid fallback node id")),
            };
            Lifecycle::Active { active_node }
        }
        DomainEvent::WorkflowCancelled { .. } => {
            state.active_tokens.clear();
            state.pending_gateway_joins.clear();
            state.active_multi_instances.clear();
            state.active_boundary_subscriptions.clear();
            state.active_scopes.clear();
            state.active_child_workflows.clear();
            state.active_ad_hoc_subprocesses.clear();
            Lifecycle::Cancelled
        }
        DomainEvent::VariablesUpdated {
            scope_instance_id,
            variables,
            local,
            ..
        } => {
            for (name, value) in variables {
                let _ = write_scoped_variable(
                    &mut state.variables,
                    &mut state.active_scopes,
                    scope_instance_id.as_ref(),
                    name.clone(),
                    value.clone(),
                    *local,
                );
            }
            state.lifecycle.clone()
        }
        DomainEvent::ChildWorkflowRequested {
            node_id,
            called_workflow,
            called_version,
            child_instance_id,
            ..
        } => {
            let count = state.active_tokens.entry(node_id.clone()).or_default();
            *count = count.saturating_add(1);
            state.active_child_workflows.insert(
                node_id.clone(),
                ActiveChildWorkflow {
                    child_instance_id: child_instance_id.clone(),
                    called_workflow: called_workflow.clone(),
                    called_version: called_version.clone(),
                },
            );
            Lifecycle::Active {
                active_node: node_id.clone(),
            }
        }
        DomainEvent::ChildWorkflowCompleted {
            node_id, outputs, ..
        } => {
            state.active_child_workflows.remove(node_id);
            state.variables.extend(outputs.clone());
            complete_active_token(&mut state.active_tokens, node_id)
        }
        DomainEvent::ChildWorkflowCancelRequested { node_id, .. } => {
            state.active_child_workflows.remove(node_id);
            if let Some(count) = state.active_tokens.get_mut(node_id) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    state.active_tokens.remove(node_id);
                }
            }
            state.lifecycle.clone()
        }
        DomainEvent::ErrorPropagated { .. }
        | DomainEvent::SignalBroadcasted { .. }
        | DomainEvent::EscalationPropagated { .. }
        | DomainEvent::CompensationTriggered { .. }
        | DomainEvent::LifecycleListenerTriggered { .. } => state.lifecycle.clone(),
        DomainEvent::ProcessInstanceMigrated {
            to_workflow_version,
            applied_mappings,
            additional_variables,
            disarmed_boundary_event_ids,
            armed_boundary_events,
            occurred_at_epoch_ms,
            ..
        } => {
            state.current_workflow_version = Some(to_workflow_version.clone());
            state.variables.extend(additional_variables.clone());
            let map_node = |node_id: &NodeId| -> NodeId {
                applied_mappings
                    .get(node_id)
                    .cloned()
                    .unwrap_or_else(|| node_id.clone())
            };
            state.active_tokens = state
                .active_tokens
                .iter()
                .map(|(k, v)| (map_node(k), *v))
                .collect();
            state.pending_gateway_joins = state
                .pending_gateway_joins
                .iter()
                .map(|(k, v)| (map_node(k), *v))
                .collect();
            state.active_multi_instances = state
                .active_multi_instances
                .iter()
                .map(|(k, v)| (map_node(k), v.clone()))
                .collect();
            state.active_child_workflows = state
                .active_child_workflows
                .iter()
                .map(|(k, v)| (map_node(k), v.clone()))
                .collect();
            state.node_loop_counts = state
                .node_loop_counts
                .iter()
                .map(|(k, v)| (map_node(k), *v))
                .collect();
            state.active_ad_hoc_subprocesses = state
                .active_ad_hoc_subprocesses
                .iter()
                .map(|(k, v)| (map_node(k), v.clone()))
                .collect();
            for scope in state.active_scopes.values_mut() {
                scope.scope_node_id = map_node(&scope.scope_node_id);
            }
            for boundary_id in disarmed_boundary_event_ids {
                state.active_boundary_subscriptions.remove(boundary_id);
            }
            for sub in state.active_boundary_subscriptions.values_mut() {
                sub.attached_node_id = map_node(&sub.attached_node_id);
                sub.target_node_id = map_node(&sub.target_node_id);
            }
            for armed in armed_boundary_events {
                state.active_boundary_subscriptions.insert(
                    armed.boundary_event_id.clone(),
                    ActiveBoundarySubscription {
                        attached_node_id: armed.attached_node_id.clone(),
                        target_node_id: armed.target_node_id.clone(),
                        cancel_activity: armed.cancel_activity,
                        trigger: armed.trigger.clone(),
                        armed_at_epoch_ms: *occurred_at_epoch_ms,
                    },
                );
            }
            match &state.lifecycle {
                Lifecycle::Active { active_node } => Lifecycle::Active {
                    active_node: map_node(active_node),
                },
                Lifecycle::Suspended { active_node } => Lifecycle::Suspended {
                    active_node: map_node(active_node),
                },
                other => other.clone(),
            }
        }
        DomainEvent::TransactionCancelled {
            transaction_node_id,
            scope_instance_id,
            ..
        } => {
            state.active_scopes.remove(scope_instance_id);
            Lifecycle::Active {
                active_node: transaction_node_id.clone(),
            }
        }
        DomainEvent::AdHocSubProcessEntered {
            node_id,
            scope_instance_id,
            ..
        } => {
            state.active_ad_hoc_subprocesses.insert(
                node_id.clone(),
                ActiveAdHocSubProcess {
                    scope_instance_id: scope_instance_id.clone(),
                    active_activities: BTreeSet::new(),
                    completed_activities: BTreeSet::new(),
                },
            );
            Lifecycle::Active {
                active_node: node_id.clone(),
            }
        }
        DomainEvent::AdHocActivityActivated {
            ad_hoc_node_id,
            activity_node_id,
            ..
        } => {
            if let Some(ad_hoc) = state.active_ad_hoc_subprocesses.get_mut(ad_hoc_node_id) {
                ad_hoc.active_activities.insert(activity_node_id.clone());
            }
            Lifecycle::Active {
                active_node: activity_node_id.clone(),
            }
        }
        DomainEvent::AdHocSubProcessCompleted {
            ad_hoc_node_id,
            scope_instance_id,
            ..
        } => {
            state.active_ad_hoc_subprocesses.remove(ad_hoc_node_id);
            state.active_scopes.remove(scope_instance_id);
            Lifecycle::Active {
                active_node: ad_hoc_node_id.clone(),
            }
        }
        DomainEvent::WorkflowInstanceModified {
            cancelled_node_ids,
            activated_node_ids,
            variables,
            ..
        } => {
            state.variables.extend(variables.clone());
            for node_id in cancelled_node_ids {
                state.active_tokens.remove(node_id);
                state.active_multi_instances.remove(node_id);
                state.active_child_workflows.remove(node_id);
                state
                    .active_boundary_subscriptions
                    .retain(|_, sub| &sub.attached_node_id != node_id);
            }
            if let Some(first) = activated_node_ids.first() {
                Lifecycle::Active {
                    active_node: first.clone(),
                }
            } else {
                state.lifecycle.clone()
            }
        }
        DomainEvent::IncidentRaised { .. } | DomainEvent::IncidentResolved { .. } => {
            state.lifecycle.clone()
        }
        DomainEvent::WorkflowBranchCompleted { end_node_id, .. } => Lifecycle::Active {
            active_node: end_node_id.clone(),
        },
        DomainEvent::WorkflowCompleted { .. } => {
            state.active_tokens.clear();
            state.pending_gateway_joins.clear();
            state.active_multi_instances.clear();
            state.active_boundary_subscriptions.clear();
            state.active_scopes.clear();
            state.active_child_workflows.clear();
            state.active_ad_hoc_subprocesses.clear();
            Lifecycle::Completed
        }
        DomainEvent::WorkflowTerminatedForCompliance { .. } => {
            state.active_tokens.clear();
            state.pending_gateway_joins.clear();
            state.active_multi_instances.clear();
            state.active_boundary_subscriptions.clear();
            state.active_scopes.clear();
            state.active_child_workflows.clear();
            state.active_ad_hoc_subprocesses.clear();
            state.active_cases.clear();
            Lifecycle::TerminatedForCompliance
        }
    };
    state
}

fn record_completed_activity_in_scopes(state: &mut InstanceState, node_id: &NodeId) {
    for scope in state.active_scopes.values_mut() {
        if !scope.retained_for_compensation && scope.iteration.is_none() {
            scope.completed_activities.push(node_id.clone());
        }
    }
    for ad_hoc in state.active_ad_hoc_subprocesses.values_mut() {
        if ad_hoc.active_activities.remove(node_id) {
            ad_hoc.completed_activities.insert(node_id.clone());
        }
    }
}

pub fn rehydrate(snapshot: Option<InstanceState>, events: &[DomainEvent]) -> InstanceState {
    events.iter().fold(snapshot.unwrap_or_default(), evolve)
}

