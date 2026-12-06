use std::collections::{BTreeMap, BTreeSet};

use crate::agenda::{
    AgendaOperation, ExecutionAgenda, MultiInstanceCountersView, OverlayVariableView,
    ScopedVariableView, write_scoped_variable,
};
use crate::feel::{VariableLookup, eval_feel, eval_feel_bool};
use crate::{
    CaseId, CaseModelId, InstanceId, NodeId, PlanItemId, ResolvedConfigSnapshot, ScopeInstanceId,
    SentryId, TaskType, TenantId,
};

use super::agenda_runner::{
    RoutingState, destroy_scope_recursive, run_agenda, state_variables_with_context,
};
use super::errors::DomainError;
use super::types::{
    ActiveBoundarySubscription, ActiveMultiInstance, AdHocOrdering, BoundaryTrigger, CaseLifecycle, CasePlanItemKind, CasePlanItemState, CasePlanItemStatus,
    Command, DecisionContext, DomainEvent, InstanceState, Lifecycle, ListenerEvent,
    MultiInstanceDefinition, MultiInstanceMode, Node, StandardLoopDefinition, VariableAggregation,
    WorkflowDefinition, WorkflowValue,
};

/// Produces domain events for a command without performing I/O.
///
/// # Errors
///
/// Returns a [`DomainError`] when the command is invalid for the current lifecycle,
/// the workflow is inconsistent, or the configured event limit would be exceeded.
#[allow(clippy::too_many_lines)]
pub fn decide(
    definition: &WorkflowDefinition,
    state: &InstanceState,
    command: &Command,
    context: DecisionContext<'_>,
) -> Result<Vec<DomainEvent>, DomainError> {
    let events = match (command, &state.lifecycle) {
        (
            Command::ActivateCase {
                case_id,
                case_model_id,
                occurred_at_epoch_ms,
            },
            _,
        ) => activate_case(
            definition,
            state,
            case_id,
            case_model_id,
            *occurred_at_epoch_ms,
        )?,
        (
            Command::EvaluateCaseSentries {
                case_id,
                occurred_at_epoch_ms,
            },
            _,
        ) => evaluate_case_sentries(
            definition,
            state,
            case_id,
            context.variables,
            *occurred_at_epoch_ms,
        )?,
        (
            Command::StartWorkflow {
                tenant_id,
                occurred_at_epoch_ms,
            },
            Lifecycle::Initial,
        ) => start_workflow_decision(
            definition,
            state,
            tenant_id,
            None,
            None,
            None,
            context,
            *occurred_at_epoch_ms,
        )?,
        (
            Command::StartChildWorkflow {
                tenant_id,
                parent_instance_id,
                parent_node_id,
                root_instance_id,
                occurred_at_epoch_ms,
            },
            Lifecycle::Initial,
        ) => start_workflow_decision(
            definition,
            state,
            tenant_id,
            Some(parent_instance_id.clone()),
            Some(parent_node_id.clone()),
            Some(root_instance_id),
            context,
            *occurred_at_epoch_ms,
        )?,
        (Command::StartWorkflow { .. } | Command::StartChildWorkflow { .. }, _) => {
            return Err(DomainError::AlreadyStarted);
        }
        (
            Command::SuspendWorkflow {
                reason,
                occurred_at_epoch_ms,
            },
            Lifecycle::Active { .. },
        ) => vec![DomainEvent::WorkflowSuspended {
            reason: reason.clone(),
            occurred_at_epoch_ms: *occurred_at_epoch_ms,
        }],
        (
            Command::ResumeWorkflow {
                occurred_at_epoch_ms,
            },
            Lifecycle::Suspended { .. },
        ) => vec![DomainEvent::WorkflowResumed {
            occurred_at_epoch_ms: *occurred_at_epoch_ms,
        }],
        (Command::ResumeWorkflow { .. }, Lifecycle::Active { .. }) => {
            return Err(DomainError::WorkflowNotSuspended);
        }
        (
            Command::CancelWorkflow {
                reason,
                occurred_at_epoch_ms,
            },
            Lifecycle::Active { .. } | Lifecycle::Suspended { .. },
        ) => cancel_workflow_decision(definition, state, reason, *occurred_at_epoch_ms),
        (
            Command::SetVariables {
                scope_instance_id,
                variables,
                local,
                occurred_at_epoch_ms,
            },
            Lifecycle::Active { .. } | Lifecycle::Suspended { .. },
        ) => {
            if let Some(scope_id) = scope_instance_id
                && !state.active_scopes.contains_key(scope_id)
            {
                return Err(DomainError::ScopeInstanceNotActive(scope_id.clone()));
            }
            let mut events = vec![DomainEvent::VariablesUpdated {
                scope_instance_id: scope_instance_id.clone(),
                variables: variables.clone(),
                local: *local,
                occurred_at_epoch_ms: *occurred_at_epoch_ms,
            }];
            let has_conditional = matches!(state.lifecycle, Lifecycle::Active { .. })
                && state
                    .active_boundary_subscriptions
                    .values()
                    .any(|sub| matches!(sub.trigger, BoundaryTrigger::Conditional { .. }));
            if has_conditional {
                let mut vars = state_variables_with_context(state, context.variables);
                let mut routing = RoutingState::from(state);
                let mut agenda = ExecutionAgenda::new();
                for (name, value) in variables {
                    write_scoped_variable(
                        &mut vars,
                        &mut routing.active_scopes,
                        scope_instance_id.as_ref(),
                        name.clone(),
                        value.clone(),
                        *local,
                    )?;
                    agenda.record_changed_variable(name.clone());
                }
                events.extend(run_agenda(
                    definition,
                    &mut agenda,
                    &mut vars,
                    &mut routing,
                    context.configuration,
                    state.root_instance_id.as_ref(),
                    state.sequence,
                    *occurred_at_epoch_ms,
                )?);
            }
            events
        }
        (
            Command::CompleteServiceTask {
                node_id,
                outputs,
                occurred_at_epoch_ms,
            },
            Lifecycle::Active { .. },
        ) if state
            .active_tokens
            .get(node_id)
            .copied()
            .unwrap_or_default()
            > 0 =>
        {
            let Node::ServiceTask { next, .. } = definition.node(node_id)? else {
                return Err(DomainError::NodeIsNotServiceTask(node_id.clone()));
            };
            let scope_id = definition.active_scope_for_node(state, node_id)?;
            let mut events = vec![DomainEvent::ServiceTaskCompleted {
                node_id: node_id.clone(),
                outputs: outputs.clone(),
                occurred_at_epoch_ms: *occurred_at_epoch_ms,
            }];
            let mut variables = state_variables_with_context(state, context.variables);
            let mut routing = RoutingState::from(state);
            for (name, value) in outputs {
                write_scoped_variable(
                    &mut variables,
                    &mut routing.active_scopes,
                    scope_id.as_ref(),
                    name.clone(),
                    value.clone(),
                    false,
                )?;
            }
            routing.complete_task(node_id)?;
            routing.record_completed_activity(scope_id.as_ref(), node_id);
            disarm_boundary_events(node_id, &mut routing, *occurred_at_epoch_ms, &mut events);
            emit_node_listeners(
                definition,
                node_id,
                ListenerEvent::NodeEnd,
                *occurred_at_epoch_ms,
                &mut events,
            );
            let mut agenda = ExecutionAgenda::new();
            for name in outputs.keys() {
                agenda.record_changed_variable(name.clone());
            }
            if !maybe_repeat_standard_loop(
                definition,
                node_id,
                scope_id.as_ref(),
                &variables,
                &mut routing,
                context.configuration,
                &mut agenda,
            )? {
                plan_after_activity_completion(
                    definition,
                    node_id,
                    next,
                    scope_id,
                    &variables,
                    &mut routing,
                    &mut agenda,
                    context.configuration.engine.max_expression_eval_steps,
                    *occurred_at_epoch_ms,
                    &mut events,
                )?;
            }
            events.extend(run_agenda(
                definition,
                &mut agenda,
                &mut variables,
                &mut routing,
                context.configuration,
                state.root_instance_id.as_ref(),
                state.sequence,
                *occurred_at_epoch_ms,
            )?);
            events
        }
        (
            Command::CompleteUserTask {
                node_id,
                decision,
                form_version_id,
                outputs,
                occurred_at_epoch_ms,
            },
            Lifecycle::Active { .. },
        ) if state
            .active_tokens
            .get(node_id)
            .copied()
            .unwrap_or_default()
            > 0 =>
        {
            let Node::UserTask {
                next,
                result_variable,
                ..
            } = definition.node(node_id)?
            else {
                return Err(DomainError::NodeIsNotUserTask(node_id.clone()));
            };
            if decision.trim().is_empty() {
                return Err(DomainError::InvalidUserTaskDecision(node_id.clone()));
            }
            if outputs.contains_key(result_variable) {
                return Err(DomainError::UserTaskOutputConflictsWithDecision(
                    result_variable.clone(),
                ));
            }
            let scope_id = definition.active_scope_for_node(state, node_id)?;
            let mut events = vec![DomainEvent::UserTaskCompleted {
                node_id: node_id.clone(),
                decision: decision.clone(),
                form_version_id: form_version_id.clone(),
                result_variable: result_variable.clone(),
                outputs: outputs.clone(),
                occurred_at_epoch_ms: *occurred_at_epoch_ms,
            }];
            let mut variables = state_variables_with_context(state, context.variables);
            let mut routing = RoutingState::from(state);
            write_scoped_variable(
                &mut variables,
                &mut routing.active_scopes,
                scope_id.as_ref(),
                result_variable.clone(),
                WorkflowValue::String(decision.clone()),
                false,
            )?;
            for (name, value) in outputs {
                write_scoped_variable(
                    &mut variables,
                    &mut routing.active_scopes,
                    scope_id.as_ref(),
                    name.clone(),
                    value.clone(),
                    false,
                )?;
            }
            routing.complete_task(node_id)?;
            routing.record_completed_activity(scope_id.as_ref(), node_id);
            disarm_boundary_events(node_id, &mut routing, *occurred_at_epoch_ms, &mut events);
            emit_node_listeners(
                definition,
                node_id,
                ListenerEvent::TaskComplete,
                *occurred_at_epoch_ms,
                &mut events,
            );
            emit_node_listeners(
                definition,
                node_id,
                ListenerEvent::NodeEnd,
                *occurred_at_epoch_ms,
                &mut events,
            );
            let mut agenda = ExecutionAgenda::new();
            agenda.record_changed_variable(result_variable.clone());
            for name in outputs.keys() {
                agenda.record_changed_variable(name.clone());
            }
            if !maybe_repeat_standard_loop(
                definition,
                node_id,
                scope_id.as_ref(),
                &variables,
                &mut routing,
                context.configuration,
                &mut agenda,
            )? {
                plan_after_activity_completion(
                    definition,
                    node_id,
                    next,
                    scope_id,
                    &variables,
                    &mut routing,
                    &mut agenda,
                    context.configuration.engine.max_expression_eval_steps,
                    *occurred_at_epoch_ms,
                    &mut events,
                )?;
            }
            events.extend(run_agenda(
                definition,
                &mut agenda,
                &mut variables,
                &mut routing,
                context.configuration,
                state.root_instance_id.as_ref(),
                state.sequence,
                *occurred_at_epoch_ms,
            )?);
            events
        }
        (
            Command::CompleteScriptTask {
                node_id,
                outputs,
                occurred_at_epoch_ms,
            },
            Lifecycle::Active { .. },
        ) if state
            .active_tokens
            .get(node_id)
            .copied()
            .unwrap_or_default()
            > 0 =>
        {
            let Node::ScriptTask { next, .. } = definition.node(node_id)? else {
                return Err(DomainError::NodeIsNotScriptTask(node_id.clone()));
            };
            let scope_id = definition.active_scope_for_node(state, node_id)?;
            let mut events = vec![DomainEvent::ScriptTaskCompleted {
                node_id: node_id.clone(),
                outputs: outputs.clone(),
                occurred_at_epoch_ms: *occurred_at_epoch_ms,
            }];
            let mut variables = state_variables_with_context(state, context.variables);
            let mut routing = RoutingState::from(state);
            for (name, value) in outputs {
                write_scoped_variable(
                    &mut variables,
                    &mut routing.active_scopes,
                    scope_id.as_ref(),
                    name.clone(),
                    value.clone(),
                    false,
                )?;
            }
            routing.complete_task(node_id)?;
            routing.record_completed_activity(scope_id.as_ref(), node_id);
            disarm_boundary_events(node_id, &mut routing, *occurred_at_epoch_ms, &mut events);
            emit_node_listeners(
                definition,
                node_id,
                ListenerEvent::NodeEnd,
                *occurred_at_epoch_ms,
                &mut events,
            );
            let mut agenda = ExecutionAgenda::new();
            for name in outputs.keys() {
                agenda.record_changed_variable(name.clone());
            }
            if !maybe_repeat_standard_loop(
                definition,
                node_id,
                scope_id.as_ref(),
                &variables,
                &mut routing,
                context.configuration,
                &mut agenda,
            )? {
                plan_after_activity_completion(
                    definition,
                    node_id,
                    next,
                    scope_id,
                    &variables,
                    &mut routing,
                    &mut agenda,
                    context.configuration.engine.max_expression_eval_steps,
                    *occurred_at_epoch_ms,
                    &mut events,
                )?;
            }
            events.extend(run_agenda(
                definition,
                &mut agenda,
                &mut variables,
                &mut routing,
                context.configuration,
                state.root_instance_id.as_ref(),
                state.sequence,
                *occurred_at_epoch_ms,
            )?);
            events
        }
        (
            Command::CompleteCallActivity {
                node_id,
                child_instance_id,
                outputs,
                error_code,
                occurred_at_epoch_ms,
            },
            Lifecycle::Active { .. },
        ) => complete_call_activity_decision(
            definition,
            state,
            node_id,
            child_instance_id,
            outputs,
            error_code.as_deref(),
            context,
            *occurred_at_epoch_ms,
        )?,
        (
            Command::CompleteServiceTask { node_id, .. }
            | Command::CompleteUserTask { node_id, .. }
            | Command::CompleteScriptTask { node_id, .. },
            Lifecycle::Active { .. },
        ) => {
            return Err(DomainError::TaskNotActive(node_id.clone()));
        }
        (
            Command::CompleteMultiInstanceIteration {
                node_id,
                iteration,
                outputs,
                occurred_at_epoch_ms,
            },
            Lifecycle::Active { .. },
        ) => complete_multi_instance_iteration(
            definition,
            state,
            node_id,
            *iteration,
            outputs,
            context,
            *occurred_at_epoch_ms,
        )?,
        (
            Command::TriggerBoundaryEvent {
                boundary_event_id,
                occurred_at_epoch_ms,
            },
            Lifecycle::Active { .. },
        ) => trigger_boundary_event(
            definition,
            state,
            boundary_event_id,
            context,
            *occurred_at_epoch_ms,
        )?,
        (
            Command::ActivateAdHocActivity {
                ad_hoc_node_id,
                activity_node_id,
                input_variables,
                occurred_at_epoch_ms,
            },
            Lifecycle::Active { .. },
        ) => activate_ad_hoc_activity_decision(
            definition,
            state,
            ad_hoc_node_id,
            activity_node_id,
            input_variables,
            context,
            *occurred_at_epoch_ms,
        )?,
        (
            Command::CompleteAdHocSubProcess {
                ad_hoc_node_id,
                occurred_at_epoch_ms,
            },
            Lifecycle::Active { .. },
        ) => complete_ad_hoc_subprocess_decision(
            definition,
            state,
            ad_hoc_node_id,
            context,
            *occurred_at_epoch_ms,
        )?,
        (Command::MigrateProcessInstance { .. }, _) => {
            return Err(DomainError::MigrationValidationFailed(
                "migration must be executed through decide_migration with source and target definitions".into(),
            ));
        }
        (
            Command::CompleteServiceTask { .. }
            | Command::CompleteUserTask { .. }
            | Command::CompleteScriptTask { .. }
            | Command::CompleteMultiInstanceIteration { .. }
            | Command::TriggerBoundaryEvent { .. }
            | Command::CompleteCallActivity { .. }
            | Command::ActivateAdHocActivity { .. }
            | Command::CompleteAdHocSubProcess { .. }
            | Command::SuspendWorkflow { .. }
            | Command::ResumeWorkflow { .. }
            | Command::CancelWorkflow { .. }
            | Command::SetVariables { .. }
            | Command::ModifyWorkflowInstance { .. },
            Lifecycle::Initial,
        ) => {
            return Err(DomainError::NotStarted);
        }
        (
            Command::ModifyWorkflowInstance {
                cancel_node_ids,
                activate_node_ids,
                variables: var_updates,
                reason,
                occurred_at_epoch_ms,
            },
            Lifecycle::Active { .. },
        ) => {
            if cancel_node_ids.is_empty() && activate_node_ids.is_empty() {
                return Err(DomainError::InvalidMigrationPlan(
                    "modify workflow instance requires at least one cancel or activate node".into(),
                ));
            }
            for node_id in activate_node_ids {
                definition.node(node_id)?;
            }
            let mut routing = RoutingState::from_instance(state);
            let mut variables = state.variables.clone();
            variables.extend(var_updates.clone());
            let mut cancelled = Vec::new();
            for node_id in cancel_node_ids {
                let had_token = routing.active_tokens.remove(node_id).is_some();
                let had_mi = routing.active_multi_instances.remove(node_id).is_some();
                let had_child = routing.active_child_workflows.remove(node_id).is_some();
                let matching_subs: Vec<NodeId> = routing
                    .active_boundary_subscriptions
                    .iter()
                    .filter(|(_, sub)| &sub.attached_node_id == node_id)
                    .map(|(id, _)| id.clone())
                    .collect();
                for sub_id in &matching_subs {
                    routing.active_boundary_subscriptions.remove(sub_id);
                }
                if had_token || had_mi || had_child || !matching_subs.is_empty() {
                    cancelled.push(node_id.clone());
                }
            }
            let mut events = vec![DomainEvent::WorkflowInstanceModified {
                cancelled_node_ids: cancelled,
                activated_node_ids: activate_node_ids.clone(),
                variables: var_updates.clone(),
                reason: reason.clone(),
                occurred_at_epoch_ms: *occurred_at_epoch_ms,
            }];
            if !activate_node_ids.is_empty() {
                let mut agenda = ExecutionAgenda::new();
                for node_id in activate_node_ids {
                    agenda.plan(AgendaOperation::ContinueProcess {
                        node_id: node_id.clone(),
                        scope_id: None,
                    });
                }
                events.extend(run_agenda(
                    definition,
                    &mut agenda,
                    &mut variables,
                    &mut routing,
                    context.configuration,
                    state.root_instance_id.as_ref(),
                    state.sequence,
                    *occurred_at_epoch_ms,
                )?);
            }
            events
        }
        (
            Command::SuspendWorkflow { .. }
            | Command::CompleteServiceTask { .. }
            | Command::CompleteUserTask { .. }
            | Command::CompleteScriptTask { .. }
            | Command::CompleteMultiInstanceIteration { .. }
            | Command::TriggerBoundaryEvent { .. }
            | Command::CompleteCallActivity { .. }
            | Command::ActivateAdHocActivity { .. }
            | Command::CompleteAdHocSubProcess { .. }
            | Command::ModifyWorkflowInstance { .. },
            Lifecycle::Suspended { .. },
        ) => {
            return Err(DomainError::WorkflowSuspended);
        }
        (
            Command::CompleteServiceTask { .. }
            | Command::CompleteUserTask { .. }
            | Command::CompleteScriptTask { .. }
            | Command::CompleteMultiInstanceIteration { .. }
            | Command::TriggerBoundaryEvent { .. }
            | Command::CompleteCallActivity { .. }
            | Command::ActivateAdHocActivity { .. }
            | Command::CompleteAdHocSubProcess { .. }
            | Command::SuspendWorkflow { .. }
            | Command::ResumeWorkflow { .. }
            | Command::CancelWorkflow { .. }
            | Command::SetVariables { .. }
            | Command::ModifyWorkflowInstance { .. },
            Lifecycle::Completed,
        ) => {
            return Err(DomainError::AlreadyCompleted);
        }
        (
            Command::CompleteServiceTask { .. }
            | Command::CompleteUserTask { .. }
            | Command::CompleteScriptTask { .. }
            | Command::CompleteMultiInstanceIteration { .. }
            | Command::TriggerBoundaryEvent { .. }
            | Command::CompleteCallActivity { .. }
            | Command::ActivateAdHocActivity { .. }
            | Command::CompleteAdHocSubProcess { .. }
            | Command::SuspendWorkflow { .. }
            | Command::ResumeWorkflow { .. }
            | Command::CancelWorkflow { .. }
            | Command::SetVariables { .. }
            | Command::ModifyWorkflowInstance { .. },
            Lifecycle::Cancelled,
        ) => {
            return Err(DomainError::AlreadyCancelled);
        }
        (
            Command::CompleteServiceTask { .. }
            | Command::CompleteUserTask { .. }
            | Command::CompleteScriptTask { .. }
            | Command::CompleteMultiInstanceIteration { .. }
            | Command::TriggerBoundaryEvent { .. }
            | Command::CompleteCallActivity { .. }
            | Command::ActivateAdHocActivity { .. }
            | Command::CompleteAdHocSubProcess { .. }
            | Command::SuspendWorkflow { .. }
            | Command::ResumeWorkflow { .. }
            | Command::CancelWorkflow { .. }
            | Command::SetVariables { .. }
            | Command::ModifyWorkflowInstance { .. },
            Lifecycle::TerminatedForCompliance,
        ) => {
            return Err(DomainError::TerminatedForCompliance);
        }
    };

    let event_count =
        u32::try_from(events.len()).map_err(|_| DomainError::DecisionLimitExceeded {
            produced: u32::MAX,
            configured_limit: context.configuration.engine.max_events_per_decision,
        })?;
    if event_count > context.configuration.engine.max_events_per_decision {
        return Err(DomainError::DecisionLimitExceeded {
            produced: event_count,
            configured_limit: context.configuration.engine.max_events_per_decision,
        });
    }
    Ok(events)
}

#[allow(clippy::too_many_arguments)]
fn start_workflow_decision(
    definition: &WorkflowDefinition,
    state: &InstanceState,
    tenant_id: &TenantId,
    parent_instance_id: Option<InstanceId>,
    parent_node_id: Option<NodeId>,
    root_instance_id: Option<&InstanceId>,
    context: DecisionContext<'_>,
    occurred_at_epoch_ms: u64,
) -> Result<Vec<DomainEvent>, DomainError> {
    if tenant_id != &definition.tenant_id {
        return Err(DomainError::TenantMismatch {
            expected: definition.tenant_id.clone(),
            actual: tenant_id.clone(),
        });
    }
    let Node::Start { next } = definition.node(&definition.start_node)? else {
        return Err(DomainError::InvalidStartNode(definition.start_node.clone()));
    };
    let mut events = vec![DomainEvent::WorkflowStarted {
        tenant_id: tenant_id.clone(),
        workflow_type: definition.workflow_type.clone(),
        workflow_version: definition.workflow_version.clone(),
        start_node_id: definition.start_node.clone(),
        initial_variables: context.variables.clone(),
        resource_branch_id: None,
        resource_branch_ancestry: Vec::new(),
        organization_version: 0,
        parent_instance_id,
        parent_node_id,
        root_instance_id: root_instance_id.cloned(),
        occurred_at_epoch_ms,
    }];
    let mut variables = state_variables_with_context(state, context.variables);
    let mut routing = RoutingState::from(state);
    emit_process_listeners(
        definition,
        ListenerEvent::ProcessStart,
        occurred_at_epoch_ms,
        &mut events,
    );
    arm_event_subprocesses(
        definition,
        None,
        &definition.start_node,
        &mut routing,
        occurred_at_epoch_ms,
        &mut events,
    )?;
    let mut agenda = ExecutionAgenda::new();
    agenda.plan(AgendaOperation::ContinueNode {
        node_id: next.clone(),
        scope_id: None,
    });
    if routing
        .active_boundary_subscriptions
        .values()
        .any(|sub| matches!(sub.trigger, BoundaryTrigger::Conditional { .. }))
    {
        for name in context.variables.keys() {
            agenda.record_changed_variable(name.clone());
        }
    }
    events.extend(run_agenda(
        definition,
        &mut agenda,
        &mut variables,
        &mut routing,
        context.configuration,
        root_instance_id,
        state.sequence,
        occurred_at_epoch_ms,
    )?);
    Ok(events)
}

pub(super) fn emit_process_listeners(
    definition: &WorkflowDefinition,
    event_kind: ListenerEvent,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) {
    for listener in definition.process_listeners() {
        if listener.event == event_kind {
            events.push(DomainEvent::LifecycleListenerTriggered {
                node_id: None,
                event_kind,
                listener_ref: listener.implementation_ref.clone(),
                implementation_version: listener.implementation_version.clone(),
                occurred_at_epoch_ms,
            });
        }
    }
}

pub(super) fn emit_node_listeners(
    definition: &WorkflowDefinition,
    node_id: &NodeId,
    event_kind: ListenerEvent,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) {
    let Some(metadata) = definition.node_execution_metadata(node_id) else {
        return;
    };
    for listener in &metadata.listeners {
        if listener.event == event_kind {
            events.push(DomainEvent::LifecycleListenerTriggered {
                node_id: Some(node_id.clone()),
                event_kind,
                listener_ref: listener.implementation_ref.clone(),
                implementation_version: listener.implementation_version.clone(),
                occurred_at_epoch_ms,
            });
        }
    }
}

pub(super) fn arm_event_subprocesses(
    definition: &WorkflowDefinition,
    parent_scope_node: Option<&NodeId>,
    attached_node_id: &NodeId,
    routing: &mut RoutingState,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<(), DomainError> {
    for (event_sub_id, interrupt_parent_scope, trigger) in
        definition.event_subprocesses_for_scope(parent_scope_node)
    {
        routing.arm_boundary(
            event_sub_id.clone(),
            ActiveBoundarySubscription {
                attached_node_id: attached_node_id.clone(),
                target_node_id: event_sub_id.clone(),
                cancel_activity: interrupt_parent_scope,
                trigger: trigger.clone(),
                armed_at_epoch_ms: occurred_at_epoch_ms,
            },
        )?;
        events.push(DomainEvent::BoundaryEventArmed {
            boundary_event_id: event_sub_id.clone(),
            attached_node_id: attached_node_id.clone(),
            target_node_id: event_sub_id.clone(),
            cancel_activity: interrupt_parent_scope,
            trigger: trigger.clone(),
            occurred_at_epoch_ms,
        });
    }
    Ok(())
}

fn cancel_workflow_decision(
    definition: &WorkflowDefinition,
    state: &InstanceState,
    reason: &str,
    occurred_at_epoch_ms: u64,
) -> Vec<DomainEvent> {
    let mut events = Vec::new();
    // Cancel active user tasks.
    for node_id in state.active_tokens.keys() {
        if matches!(definition.nodes.get(node_id), Some(Node::UserTask { .. })) {
            events.push(DomainEvent::UserTaskCancelled {
                node_id: node_id.clone(),
                reason: format!("workflow_cancelled:{reason}"),
                occurred_at_epoch_ms,
            });
            emit_node_listeners(
                definition,
                node_id,
                ListenerEvent::TaskCancel,
                occurred_at_epoch_ms,
                &mut events,
            );
        }
    }
    // Cancel active child workflows.
    for (node_id, child) in &state.active_child_workflows {
        events.push(DomainEvent::ChildWorkflowCancelRequested {
            node_id: node_id.clone(),
            child_instance_id: child.child_instance_id.clone(),
            reason: format!("workflow_cancelled:{reason}"),
            occurred_at_epoch_ms,
        });
    }
    // Disarm all boundary subscriptions grouped by owner.
    let mut by_owner = BTreeMap::<NodeId, Vec<NodeId>>::new();
    for (boundary_id, sub) in &state.active_boundary_subscriptions {
        by_owner
            .entry(sub.attached_node_id.clone())
            .or_default()
            .push(boundary_id.clone());
    }
    for (owner, boundary_event_ids) in by_owner {
        events.push(DomainEvent::BoundaryEventsDisarmed {
            attached_node_id: owner,
            boundary_event_ids,
            occurred_at_epoch_ms,
        });
    }
    // Cancel scopes deepest-first (longest scope_instance_id first, then lexicographical).
    let mut scopes: Vec<_> = state.active_scopes.iter().collect();
    scopes.sort_by(|(a, _), (b, _)| {
        b.as_str()
            .len()
            .cmp(&a.as_str().len())
            .then_with(|| a.cmp(b))
    });
    for (scope_instance_id, scope) in scopes {
        events.push(DomainEvent::ScopeCancelled {
            scope_instance_id: scope_instance_id.clone(),
            scope_node_id: scope.scope_node_id.clone(),
            reason: reason.to_owned(),
            occurred_at_epoch_ms,
        });
    }
    events.push(DomainEvent::WorkflowCancelled {
        reason: reason.to_owned(),
        occurred_at_epoch_ms,
    });
    events
}

#[allow(clippy::too_many_arguments)]
fn complete_call_activity_decision(
    definition: &WorkflowDefinition,
    state: &InstanceState,
    node_id: &NodeId,
    child_instance_id: &InstanceId,
    outputs: &BTreeMap<String, WorkflowValue>,
    error_code: Option<&str>,
    context: DecisionContext<'_>,
    occurred_at_epoch_ms: u64,
) -> Result<Vec<DomainEvent>, DomainError> {
    let Node::CallActivity {
        output_mappings,
        next,
        ..
    } = definition.node(node_id)?
    else {
        return Err(DomainError::NodeIsNotCallActivity(node_id.clone()));
    };
    let active_child = state
        .active_child_workflows
        .get(node_id)
        .ok_or_else(|| DomainError::TaskNotActive(node_id.clone()))?;
    if &active_child.child_instance_id != child_instance_id {
        return Err(DomainError::ChildWorkflowMismatch {
            node: node_id.clone(),
            expected: active_child.child_instance_id.clone(),
            actual: child_instance_id.clone(),
        });
    }
    let scope_id = definition.active_scope_for_node(state, node_id)?;
    let mut variables = state_variables_with_context(state, context.variables);
    let mut routing = RoutingState::from(state);
    let mut events = Vec::new();
    let mut agenda = ExecutionAgenda::new();

    if let Some(code) = error_code {
        routing.active_child_workflows.remove(node_id);
        agenda.plan(AgendaOperation::PropagateError {
            from_scope_id: scope_id,
            origin_node: node_id.clone(),
            error_code: code.to_owned(),
        });
        events.extend(run_agenda(
            definition,
            &mut agenda,
            &mut variables,
            &mut routing,
            context.configuration,
            state.root_instance_id.as_ref(),
            state.sequence,
            occurred_at_epoch_ms,
        )?);
        return Ok(events);
    }

    let mapped_outputs = if output_mappings.is_empty() {
        outputs.clone()
    } else {
        let mut mapped = BTreeMap::new();
        for mapping in output_mappings {
            let value = eval_feel(
                &mapping.source_expr,
                outputs,
                context.configuration.engine.max_expression_eval_steps,
            )?;
            mapped.insert(mapping.target_variable.clone(), value);
        }
        mapped
    };
    for (name, value) in &mapped_outputs {
        write_scoped_variable(
            &mut variables,
            &mut routing.active_scopes,
            scope_id.as_ref(),
            name.clone(),
            value.clone(),
            false,
        )?;
        agenda.record_changed_variable(name.clone());
    }
    routing.active_child_workflows.remove(node_id);
    routing.complete_task(node_id)?;
    events.push(DomainEvent::ChildWorkflowCompleted {
        node_id: node_id.clone(),
        child_instance_id: child_instance_id.clone(),
        outputs: mapped_outputs,
        occurred_at_epoch_ms,
    });
    disarm_boundary_events(node_id, &mut routing, occurred_at_epoch_ms, &mut events);
    emit_node_listeners(
        definition,
        node_id,
        ListenerEvent::NodeEnd,
        occurred_at_epoch_ms,
        &mut events,
    );
    agenda.plan(AgendaOperation::ContinueNode {
        node_id: next.clone(),
        scope_id,
    });
    events.extend(run_agenda(
        definition,
        &mut agenda,
        &mut variables,
        &mut routing,
        context.configuration,
        state.root_instance_id.as_ref(),
        state.sequence,
        occurred_at_epoch_ms,
    )?);
    Ok(events)
}

fn activate_case(
    definition: &WorkflowDefinition,
    state: &InstanceState,
    case_id: &CaseId,
    case_model_id: &CaseModelId,
    occurred_at_epoch_ms: u64,
) -> Result<Vec<DomainEvent>, DomainError> {
    if state.active_cases.contains_key(case_id) {
        return Err(DomainError::CaseAlreadyActivated(case_id.clone()));
    }
    let model = definition.case_model(case_model_id)?;
    let mut events = vec![DomainEvent::CaseActivated {
        case_id: case_id.clone(),
        case_model_id: case_model_id.clone(),
        stage_ids: model.stages.iter().map(|stage| stage.id.clone()).collect(),
        milestone_ids: model
            .milestones
            .iter()
            .map(|milestone| milestone.id.clone())
            .collect(),
        occurred_at_epoch_ms,
    }];
    for stage in &model.stages {
        if stage.entry_sentry_ids.is_empty() {
            events.push(DomainEvent::CasePlanItemTransitioned {
                case_id: case_id.clone(),
                plan_item_id: stage.id.clone(),
                kind: CasePlanItemKind::Stage,
                status: CasePlanItemStatus::Active,
                satisfied_sentry_ids: Vec::new(),
                occurred_at_epoch_ms,
            });
        }
    }
    Ok(events)
}

fn evaluate_case_sentries(
    definition: &WorkflowDefinition,
    state: &InstanceState,
    case_id: &CaseId,
    facts: &BTreeMap<String, WorkflowValue>,
    occurred_at_epoch_ms: u64,
) -> Result<Vec<DomainEvent>, DomainError> {
    let active = state
        .active_cases
        .get(case_id)
        .ok_or_else(|| DomainError::CaseNotActive(case_id.clone()))?;
    if active.lifecycle == CaseLifecycle::Completed {
        return Err(DomainError::CaseAlreadyCompleted(case_id.clone()));
    }
    let model = definition.case_model(&active.model_id)?;
    let variables = state_variables_with_context(state, facts);
    let mut satisfied = active.satisfied_sentries.clone();
    let mut events = Vec::new();
    for sentry in &model.sentries {
        if !satisfied.contains(&sentry.id) && sentry.condition.evaluate(&variables)? {
            satisfied.insert(sentry.id.clone());
            events.push(DomainEvent::CaseSentrySatisfied {
                case_id: case_id.clone(),
                sentry_id: sentry.id.clone(),
                occurred_at_epoch_ms,
            });
        }
    }
    if events.is_empty() {
        return Err(DomainError::NoCaseSentrySatisfied(case_id.clone()));
    }

    let mut projected = active.plan_items.clone();
    for stage in &model.stages {
        let current = projected
            .get(&stage.id)
            .map(|item| item.status)
            .ok_or_else(|| DomainError::UnknownCasePlanItem(stage.id.clone()))?;
        if current == CasePlanItemStatus::Available
            && any_sentry_satisfied(&stage.entry_sentry_ids, &satisfied)
        {
            push_case_transition(
                &mut events,
                &mut projected,
                case_id,
                &stage.id,
                CasePlanItemKind::Stage,
                CasePlanItemStatus::Active,
                &stage.entry_sentry_ids,
                &satisfied,
                occurred_at_epoch_ms,
            );
        }
        if projected.get(&stage.id).map(|item| item.status) == Some(CasePlanItemStatus::Active)
            && !stage.exit_sentry_ids.is_empty()
            && any_sentry_satisfied(&stage.exit_sentry_ids, &satisfied)
        {
            push_case_transition(
                &mut events,
                &mut projected,
                case_id,
                &stage.id,
                CasePlanItemKind::Stage,
                CasePlanItemStatus::Completed,
                &stage.exit_sentry_ids,
                &satisfied,
                occurred_at_epoch_ms,
            );
        }
    }
    for milestone in &model.milestones {
        let current = projected
            .get(&milestone.id)
            .map(|item| item.status)
            .ok_or_else(|| DomainError::UnknownCasePlanItem(milestone.id.clone()))?;
        if current == CasePlanItemStatus::Available
            && !milestone.entry_sentry_ids.is_empty()
            && any_sentry_satisfied(&milestone.entry_sentry_ids, &satisfied)
        {
            push_case_transition(
                &mut events,
                &mut projected,
                case_id,
                &milestone.id,
                CasePlanItemKind::Milestone,
                CasePlanItemStatus::Completed,
                &milestone.entry_sentry_ids,
                &satisfied,
                occurred_at_epoch_ms,
            );
        }
    }
    if !projected.is_empty()
        && projected
            .values()
            .all(|item| item.status == CasePlanItemStatus::Completed)
    {
        events.push(DomainEvent::CaseCompleted {
            case_id: case_id.clone(),
            occurred_at_epoch_ms,
        });
    }
    Ok(events)
}

fn any_sentry_satisfied(ids: &[SentryId], satisfied: &BTreeSet<SentryId>) -> bool {
    ids.iter().any(|id| satisfied.contains(id))
}

#[allow(clippy::too_many_arguments)]
fn push_case_transition(
    events: &mut Vec<DomainEvent>,
    projected: &mut BTreeMap<PlanItemId, CasePlanItemState>,
    case_id: &CaseId,
    plan_item_id: &PlanItemId,
    kind: CasePlanItemKind,
    status: CasePlanItemStatus,
    governing_sentries: &[SentryId],
    satisfied: &BTreeSet<SentryId>,
    occurred_at_epoch_ms: u64,
) {
    projected.insert(plan_item_id.clone(), CasePlanItemState { kind, status });
    events.push(DomainEvent::CasePlanItemTransitioned {
        case_id: case_id.clone(),
        plan_item_id: plan_item_id.clone(),
        kind,
        status,
        satisfied_sentry_ids: governing_sentries
            .iter()
            .filter(|id| satisfied.contains(*id))
            .cloned()
            .collect(),
        occurred_at_epoch_ms,
    });
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn complete_multi_instance_iteration(
    definition: &WorkflowDefinition,
    state: &InstanceState,
    node_id: &NodeId,
    iteration: u32,
    outputs: &BTreeMap<String, WorkflowValue>,
    context: DecisionContext<'_>,
    occurred_at_epoch_ms: u64,
) -> Result<Vec<DomainEvent>, DomainError> {
    let (Node::ServiceTask { next, .. }
    | Node::UserTask { next, .. }
    | Node::ScriptTask { next, .. }
    | Node::CallActivity { next, .. }
    | Node::SubProcess { next, .. }
    | Node::Transaction { next, .. }) = definition.node(node_id)?
    else {
        return Err(DomainError::NodeIsNotMultiInstanceActivity(node_id.clone()));
    };
    let active = state
        .active_multi_instances
        .get(node_id)
        .ok_or_else(|| DomainError::MultiInstanceNotActive(node_id.clone()))?;
    if !active.active_iterations.contains(&iteration) {
        return Err(DomainError::MultiInstanceIterationNotActive {
            node: node_id.clone(),
            iteration,
        });
    }

    let mut events = vec![DomainEvent::MultiInstanceIterationCompleted {
        node_id: node_id.clone(),
        iteration,
        outputs: outputs.clone(),
        occurred_at_epoch_ms,
    }];
    let mut routing = RoutingState::from(state);
    let progress = routing.complete_multi_instance_iteration(node_id, iteration, outputs)?;
    let spec = definition
        .node_execution_metadata(node_id)
        .and_then(|metadata| metadata.multi_instance.as_ref())
        .ok_or_else(|| DomainError::MultiInstanceNotActive(node_id.clone()))?;
    let completion_condition_satisfied = !progress.completed
        && evaluate_multi_instance_completion(
            node_id,
            spec,
            &routing,
            state,
            context.variables,
            context.configuration.engine.max_expression_eval_steps,
        )?;
    if progress.completed || completion_condition_satisfied {
        let (cancelled_iterations, collected_outputs) = routing
            .active_multi_instances
            .get(node_id)
            .map(|active| {
                let cancelled = if completion_condition_satisfied {
                    active.active_iterations.iter().copied().collect()
                } else {
                    Vec::new()
                };
                let mut merged_outputs = active.iteration_outputs.clone();
                for (iter, iter_scope_id) in &active.iteration_scopes {
                    if active.completed_iterations.contains(iter)
                        && let Some(scope) = routing.active_scopes.get(iter_scope_id)
                        && !scope.local_variables.is_empty()
                    {
                        let entry = merged_outputs.entry(*iter).or_default();
                        for (k, v) in &scope.local_variables {
                            entry.entry(k.clone()).or_insert_with(|| v.clone());
                        }
                    }
                }
                (cancelled, merged_outputs)
            })
            .unwrap_or_default();
        routing.finish_multi_instance(node_id);
        events.push(DomainEvent::MultiInstanceCompleted {
            node_id: node_id.clone(),
            completion_condition_satisfied,
            cancelled_iterations,
            occurred_at_epoch_ms,
        });
        let scope_id = definition.active_scope_for_node(state, node_id)?;
        let mut variables = state_variables_with_context(state, context.variables);
        let mut agenda = ExecutionAgenda::new();
        if !spec.aggregations.is_empty() {
            let scoped_vars =
                ScopedVariableView::new(&variables, &routing.active_scopes, scope_id.as_ref());
            let aggregated = materialize_variable_aggregations(
                &spec.aggregations,
                &collected_outputs,
                &scoped_vars,
                context.configuration.engine.max_expression_eval_steps,
            )?;
            for (name, value) in &aggregated {
                write_scoped_variable(
                    &mut variables,
                    &mut routing.active_scopes,
                    scope_id.as_ref(),
                    name.clone(),
                    value.clone(),
                    false,
                )?;
                agenda.record_changed_variable(name.clone());
            }
            events.push(DomainEvent::VariablesUpdated {
                scope_instance_id: scope_id.clone(),
                variables: aggregated,
                local: false,
                occurred_at_epoch_ms,
            });
        }
        disarm_boundary_events(node_id, &mut routing, occurred_at_epoch_ms, &mut events);
        emit_node_listeners(
            definition,
            node_id,
            ListenerEvent::NodeEnd,
            occurred_at_epoch_ms,
            &mut events,
        );
        agenda.plan(AgendaOperation::ContinueNode {
            node_id: next.clone(),
            scope_id,
        });
        events.extend(run_agenda(
            definition,
            &mut agenda,
            &mut variables,
            &mut routing,
            context.configuration,
            state.root_instance_id.as_ref(),
            state.sequence,
            occurred_at_epoch_ms,
        )?);
    } else {
        let active = routing
            .active_multi_instances
            .get(node_id)
            .ok_or_else(|| DomainError::MultiInstanceNotActive(node_id.clone()))?;
        if active.next_iteration < active.total_instances {
            let (next_iteration, task_type, item) =
                routing.activate_next_multi_instance(node_id)?;
            events.push(DomainEvent::MultiInstanceIterationActivated {
                node_id: node_id.clone(),
                task_type,
                iteration: next_iteration,
                item,
                occurred_at_epoch_ms,
            });
        }
    }
    Ok(events)
}

fn materialize_variable_aggregations<V: VariableLookup>(
    aggregations: &[VariableAggregation],
    iteration_outputs: &BTreeMap<u32, BTreeMap<String, WorkflowValue>>,
    base_vars: &V,
    max_expr_steps: u32,
) -> Result<BTreeMap<String, WorkflowValue>, DomainError> {
    let mut result = BTreeMap::new();
    for agg in aggregations {
        let mut collected = Vec::with_capacity(iteration_outputs.len());
        for outputs in iteration_outputs.values() {
            if agg.fields.is_empty() {
                let value = agg
                    .source_variable
                    .as_deref()
                    .and_then(|src| outputs.get(src))
                    .cloned()
                    .unwrap_or(WorkflowValue::Null);
                collected.push(value);
            } else {
                let eval_vars = OverlayVariableView::new(outputs, base_vars);
                let mut map = BTreeMap::new();
                for field in &agg.fields {
                    let val = eval_feel(&field.source_expr, &eval_vars, max_expr_steps)?;
                    map.insert(field.target_variable.clone(), val);
                }
                collected.push(WorkflowValue::Map(map));
            }
        }
        result.insert(agg.target_variable.clone(), WorkflowValue::List(collected));
    }
    Ok(result)
}

fn evaluate_multi_instance_completion(
    node_id: &NodeId,
    spec: &MultiInstanceDefinition,
    routing: &RoutingState,
    state: &InstanceState,
    context_variables: &BTreeMap<String, WorkflowValue>,
    max_expr_steps: u32,
) -> Result<bool, DomainError> {
    if spec.completion_condition.is_none() && spec.completion_feel_expression.is_none() {
        return Ok(false);
    }
    let active = routing
        .active_multi_instances
        .get(node_id)
        .ok_or_else(|| DomainError::MultiInstanceNotActive(node_id.clone()))?;
    let active_count = i64::try_from(active.active_iterations.len())
        .map_err(|_| DomainError::TokenCountOverflow(node_id.clone()))?;
    let completed_count = i64::try_from(active.completed_iterations.len())
        .map_err(|_| DomainError::TokenCountOverflow(node_id.clone()))?;
    let overlaid = OverlayVariableView::new(context_variables, &state.variables);
    let variables = MultiInstanceCountersView::new(
        i64::from(active.total_instances),
        active_count,
        completed_count,
        0,
        &overlaid,
    );
    if let Some(feel) = spec.completion_feel_expression.as_ref() {
        eval_feel_bool(feel, &variables, max_expr_steps)
    } else if let Some(condition) = spec.completion_condition.as_ref() {
        condition.evaluate(&variables)
    } else {
        Ok(false)
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
enum SubscriptionKind {
    AttachedBoundary,
    WaitStateCatch,
    EventSubProcess,
}

fn validate_subscription_against_definition(
    definition: &WorkflowDefinition,
    subscription_id: &NodeId,
    subscription: &ActiveBoundarySubscription,
) -> Result<SubscriptionKind, DomainError> {
    if let Some((owner, boundary)) = definition.boundary_event(subscription_id) {
        if owner != &subscription.attached_node_id
            || boundary.target != subscription.target_node_id
            || boundary.cancel_activity != subscription.cancel_activity
            || boundary.trigger != subscription.trigger
        {
            return Err(DomainError::BoundarySubscriptionDefinitionMismatch(
                subscription_id.clone(),
            ));
        }
        return Ok(SubscriptionKind::AttachedBoundary);
    }
    if let Ok(node) = definition.node(subscription_id) {
        match node {
            Node::IntermediateCatchEvent { trigger, next } => {
                if &subscription.attached_node_id != subscription_id
                    || &subscription.target_node_id != next
                    || !subscription.cancel_activity
                    || &subscription.trigger != trigger
                {
                    return Err(DomainError::BoundarySubscriptionDefinitionMismatch(
                        subscription_id.clone(),
                    ));
                }
                return Ok(SubscriptionKind::WaitStateCatch);
            }
            Node::ReceiveTask { message_ref, next } => {
                let expected_trigger = BoundaryTrigger::Message {
                    message_ref: message_ref.clone(),
                };
                if &subscription.attached_node_id != subscription_id
                    || &subscription.target_node_id != next
                    || !subscription.cancel_activity
                    || subscription.trigger != expected_trigger
                {
                    return Err(DomainError::BoundarySubscriptionDefinitionMismatch(
                        subscription_id.clone(),
                    ));
                }
                return Ok(SubscriptionKind::WaitStateCatch);
            }
            Node::EventSubProcess {
                interrupt_parent_scope,
                trigger,
                ..
            } => {
                let expected_owner = definition
                    .owner_scope_id(subscription_id)
                    .unwrap_or(&definition.start_node);
                if &subscription.attached_node_id != expected_owner
                    || &subscription.target_node_id != subscription_id
                    || subscription.cancel_activity != *interrupt_parent_scope
                    || &subscription.trigger != trigger
                {
                    return Err(DomainError::BoundarySubscriptionDefinitionMismatch(
                        subscription_id.clone(),
                    ));
                }
                return Ok(SubscriptionKind::EventSubProcess);
            }
            _ => {}
        }
    }
    if let Ok(Node::EventBasedGateway { branches }) = definition.node(&subscription.attached_node_id)
        && let Some(branch) = branches
            .iter()
            .find(|branch| &branch.catch_node_id == subscription_id)
    {
        if branch.target != subscription.target_node_id
            || !subscription.cancel_activity
            || branch.trigger != subscription.trigger
        {
            return Err(DomainError::BoundarySubscriptionDefinitionMismatch(
                subscription_id.clone(),
            ));
        }
        return Ok(SubscriptionKind::WaitStateCatch);
    }
    Err(DomainError::UnknownBoundaryEvent(subscription_id.clone()))
}

#[allow(clippy::too_many_lines)]
fn trigger_boundary_event(
    definition: &WorkflowDefinition,
    state: &InstanceState,
    boundary_event_id: &NodeId,
    context: DecisionContext<'_>,
    occurred_at_epoch_ms: u64,
) -> Result<Vec<DomainEvent>, DomainError> {
    let subscription = state
        .active_boundary_subscriptions
        .get(boundary_event_id)
        .ok_or_else(|| DomainError::BoundaryEventNotArmed(boundary_event_id.clone()))?;
    let mut routing = RoutingState::from(state);
    let mut agenda = ExecutionAgenda::new();
    let mut events = Vec::new();
    let mut variables = state_variables_with_context(state, context.variables);
    fire_subscription(
        definition,
        &mut routing,
        &mut agenda,
        boundary_event_id,
        subscription,
        occurred_at_epoch_ms,
        &mut events,
    )?;
    events.extend(run_agenda(
        definition,
        &mut agenda,
        &mut variables,
        &mut routing,
        context.configuration,
        state.root_instance_id.as_ref(),
        state.sequence,
        occurred_at_epoch_ms,
    )?);
    Ok(events)
}

#[allow(clippy::too_many_lines)]
pub(super) fn fire_subscription(
    definition: &WorkflowDefinition,
    routing: &mut RoutingState,
    agenda: &mut ExecutionAgenda,
    subscription_id: &NodeId,
    subscription: &ActiveBoundarySubscription,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<(), DomainError> {
    let kind = validate_subscription_against_definition(definition, subscription_id, subscription)?;
    let owner = &subscription.attached_node_id;
    let target = &subscription.target_node_id;
    let cancel_activity = subscription.cancel_activity;

    match kind {
        SubscriptionKind::WaitStateCatch => {
            if !routing.active_boundary_subscriptions.contains_key(subscription_id) {
                return Err(DomainError::BoundaryOwnerNotActive(owner.clone()));
            }
            events.push(DomainEvent::BoundaryEventTriggered {
                boundary_event_id: subscription_id.clone(),
                attached_node_id: owner.clone(),
                target_node_id: target.clone(),
                cancel_activity: true,
                cancelled_iterations: Vec::new(),
                cancelled_task_tokens: 0,
                occurred_at_epoch_ms,
            });
            let scope_id = active_scope_in_routing(definition, routing, owner)?;
            routing.disarm_boundaries(owner);
            emit_node_listeners(
                definition,
                owner,
                ListenerEvent::NodeEnd,
                occurred_at_epoch_ms,
                events,
            );
            agenda.plan(AgendaOperation::ContinueNode {
                node_id: target.clone(),
                scope_id,
            });
            Ok(())
        }
        SubscriptionKind::EventSubProcess => {
            let parent_scope_node = definition.owner_scope_id(subscription_id);
            let parent_scope_instance = if let Some(parent_node) = parent_scope_node {
                let found = routing
                    .active_scopes
                    .iter()
                    .find(|(_, scope)| &scope.scope_node_id == parent_node)
                    .map(|(id, _)| id.clone())
                    .ok_or_else(|| DomainError::BoundaryOwnerNotActive(parent_node.clone()))?;
                Some(found)
            } else {
                None
            };
            if cancel_activity {
                if let Some(ref parent_id) = parent_scope_instance {
                    cancel_scope_children(
                        definition,
                        routing,
                        parent_id,
                        &format!("event_subprocess:{subscription_id}"),
                        occurred_at_epoch_ms,
                        events,
                    )?;
                } else {
                    cancel_root_work_for_event_subprocess(
                        definition,
                        routing,
                        &format!("event_subprocess:{subscription_id}"),
                        occurred_at_epoch_ms,
                        events,
                    );
                }
            }
            events.push(DomainEvent::BoundaryEventTriggered {
                boundary_event_id: subscription_id.clone(),
                attached_node_id: owner.clone(),
                target_node_id: target.clone(),
                cancel_activity,
                cancelled_iterations: Vec::new(),
                cancelled_task_tokens: 0,
                occurred_at_epoch_ms,
            });
            if cancel_activity {
                routing.disarm_boundaries(owner);
            }
            agenda.plan(AgendaOperation::ContinueNode {
                node_id: subscription_id.clone(),
                scope_id: parent_scope_instance,
            });
            Ok(())
        }
        SubscriptionKind::AttachedBoundary => {
            let normal_tokens = routing.active_tokens.get(owner).copied().unwrap_or_default();
            let multi_instance = routing.active_multi_instances.get(owner).cloned();
            let active_scope = routing
                .active_scopes
                .iter()
                .find(|(_, scope)| &scope.scope_node_id == owner)
                .map(|(id, scope)| (id.clone(), scope.parent_scope_instance_id.clone()));
            let has_wait_catch = routing.active_boundary_subscriptions.contains_key(owner);
            if normal_tokens == 0
                && multi_instance.is_none()
                && active_scope.is_none()
                && !has_wait_catch
            {
                return Err(DomainError::BoundaryOwnerNotActive(owner.clone()));
            }
            let cancelled_iterations = if cancel_activity {
                multi_instance
                    .map(|active| active.active_iterations.iter().copied().collect())
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            let cancelled_task_tokens = u32::from(cancel_activity && normal_tokens > 0);
            events.push(DomainEvent::BoundaryEventTriggered {
                boundary_event_id: subscription_id.clone(),
                attached_node_id: owner.clone(),
                target_node_id: target.clone(),
                cancel_activity,
                cancelled_iterations,
                cancelled_task_tokens,
                occurred_at_epoch_ms,
            });
            if cancel_activity {
                if let Some((scope_instance_id, parent_scope_id)) = active_scope {
                    agenda.plan(AgendaOperation::DestroyScope {
                        scope_instance_id,
                        reason: format!("boundary:{subscription_id}"),
                    });
                    agenda.plan(AgendaOperation::ContinueNode {
                        node_id: target.clone(),
                        scope_id: parent_scope_id,
                    });
                } else {
                    if matches!(definition.node(owner)?, Node::UserTask { .. }) {
                        events.push(DomainEvent::UserTaskCancelled {
                            node_id: owner.clone(),
                            reason: format!("boundary:{subscription_id}"),
                            occurred_at_epoch_ms,
                        });
                        emit_node_listeners(
                            definition,
                            owner,
                            ListenerEvent::TaskCancel,
                            occurred_at_epoch_ms,
                            events,
                        );
                    }
                    if let Some(child) = routing.active_child_workflows.remove(owner) {
                        events.push(DomainEvent::ChildWorkflowCancelRequested {
                            node_id: owner.clone(),
                            child_instance_id: child.child_instance_id,
                            reason: format!("boundary:{subscription_id}"),
                            occurred_at_epoch_ms,
                        });
                    }
                    let scope_id = active_scope_in_routing(definition, routing, owner)?;
                    routing.cancel_activity(owner, cancelled_task_tokens)?;
                    agenda.plan(AgendaOperation::ContinueNode {
                        node_id: target.clone(),
                        scope_id,
                    });
                }
            } else {
                let target_scope = if let Some((_, parent_scope_id)) = active_scope {
                    parent_scope_id
                } else {
                    active_scope_in_routing(definition, routing, owner)?
                };
                agenda.plan(AgendaOperation::ContinueNode {
                    node_id: target.clone(),
                    scope_id: target_scope,
                });
            }
            Ok(())
        }
    }
}

pub(super) fn active_scope_in_routing(
    definition: &WorkflowDefinition,
    routing: &RoutingState,
    node_id: &NodeId,
) -> Result<Option<ScopeInstanceId>, DomainError> {
    let Some(owner_scope_id) = definition.owner_scope_id(node_id) else {
        return Ok(None);
    };
    let mut matches = routing
        .active_scopes
        .iter()
        .filter(|(_, scope)| &scope.scope_node_id == owner_scope_id)
        .map(|(id, _)| id.clone());
    let found = matches.next();
    if found.is_some() && matches.next().is_some() {
        return Err(DomainError::AmbiguousActiveScope(owner_scope_id.clone()));
    }
    found
        .map(Some)
        .ok_or_else(|| DomainError::ScopeNotActive(owner_scope_id.clone()))
}

pub(super) fn cancel_root_work_for_event_subprocess(
    definition: &WorkflowDefinition,
    routing: &mut RoutingState,
    reason: &str,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) {
    let token_nodes: Vec<NodeId> = routing.active_tokens.keys().cloned().collect();
    for node_id in token_nodes {
        if matches!(definition.nodes.get(&node_id), Some(Node::UserTask { .. })) {
            events.push(DomainEvent::UserTaskCancelled {
                node_id: node_id.clone(),
                reason: reason.to_owned(),
                occurred_at_epoch_ms,
            });
            emit_node_listeners(
                definition,
                &node_id,
                ListenerEvent::TaskCancel,
                occurred_at_epoch_ms,
                events,
            );
        }
    }
    let children: Vec<_> = routing.active_child_workflows.iter().map(|(n, c)| (n.clone(), c.clone())).collect();
    for (node_id, child) in children {
        events.push(DomainEvent::ChildWorkflowCancelRequested {
            node_id,
            child_instance_id: child.child_instance_id,
            reason: reason.to_owned(),
            occurred_at_epoch_ms,
        });
    }
    let mut scopes: Vec<_> = routing
        .active_scopes
        .iter()
        .map(|(id, s)| (id.clone(), s.scope_node_id.clone()))
        .collect();
    scopes.sort_by(|(a, _), (b, _)| {
        b.as_str()
            .len()
            .cmp(&a.as_str().len())
            .then_with(|| a.cmp(b))
    });
    for (scope_instance_id, scope_node_id) in scopes {
        events.push(DomainEvent::ScopeCancelled {
            scope_instance_id,
            scope_node_id,
            reason: reason.to_owned(),
            occurred_at_epoch_ms,
        });
    }
    routing.active_tokens.clear();
    routing.pending_joins.clear();
    routing.active_multi_instances.clear();
    routing.active_boundary_subscriptions.clear();
    routing.active_scopes.clear();
    routing.active_child_workflows.clear();
}

pub(super) fn cancel_scope_children(
    definition: &WorkflowDefinition,
    routing: &mut RoutingState,
    parent_scope_instance_id: &ScopeInstanceId,
    reason: &str,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<(), DomainError> {
    let parent_scope_node = routing
        .active_scopes
        .get(parent_scope_instance_id)
        .ok_or_else(|| DomainError::ScopeInstanceNotActive(parent_scope_instance_id.clone()))?
        .scope_node_id
        .clone();
    // Destroy any descendant scopes first.
    let child_scopes: Vec<ScopeInstanceId> = routing
        .active_scopes
        .iter()
        .filter(|(_, s)| s.parent_scope_instance_id.as_ref() == Some(parent_scope_instance_id))
        .map(|(id, _)| id.clone())
        .collect();
    for child_id in child_scopes {
        destroy_scope_recursive(
            definition,
            routing,
            &child_id,
            reason,
            occurred_at_epoch_ms,
            events,
        )?;
    }
    // Cancel all nodes directly owned by parent_scope_node.
    let owned_nodes: Vec<NodeId> = definition
        .nodes
        .keys()
        .filter(|node_id| definition.owner_scope_id(node_id) == Some(&parent_scope_node))
        .cloned()
        .collect();
    for node_id in &owned_nodes {
        let had_token = routing.active_tokens.remove(node_id).unwrap_or_default() > 0;
        let had_mi = routing.active_multi_instances.remove(node_id).is_some();
        if (had_token || had_mi)
            && matches!(definition.nodes.get(node_id), Some(Node::UserTask { .. }))
        {
            events.push(DomainEvent::UserTaskCancelled {
                node_id: node_id.clone(),
                reason: reason.to_owned(),
                occurred_at_epoch_ms,
            });
            emit_node_listeners(
                definition,
                node_id,
                ListenerEvent::TaskCancel,
                occurred_at_epoch_ms,
                events,
            );
        }
        if let Some(child) = routing.active_child_workflows.remove(node_id) {
            events.push(DomainEvent::ChildWorkflowCancelRequested {
                node_id: node_id.clone(),
                child_instance_id: child.child_instance_id,
                reason: reason.to_owned(),
                occurred_at_epoch_ms,
            });
        }
        routing.pending_joins.remove(node_id);
        disarm_boundary_events(node_id, routing, occurred_at_epoch_ms, events);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn start_multi_instance(
    node_id: &NodeId,
    task_type: &TaskType,
    spec: &MultiInstanceDefinition,
    variables: &BTreeMap<String, WorkflowValue>,
    scope_id: Option<&ScopeInstanceId>,
    routing: &mut RoutingState,
    configuration: &ResolvedConfigSnapshot,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<bool, DomainError> {
    let (total_instances, items) = {
        let scoped_vars = ScopedVariableView::new(variables, &routing.active_scopes, scope_id);
        materialize_multi_instance(node_id, spec, &scoped_vars)?
    };
    if total_instances > configuration.engine.max_multi_instance_cardinality {
        return Err(DomainError::MultiInstanceCardinalityExceeded {
            node: node_id.clone(),
            actual: total_instances,
            configured_limit: configuration.engine.max_multi_instance_cardinality,
        });
    }
    let max_parallelism = match spec.mode {
        MultiInstanceMode::Sequential => 1,
        MultiInstanceMode::Parallel => spec
            .max_parallelism
            .unwrap_or(configuration.engine.default_multi_instance_parallelism),
    }
    .min(total_instances.max(1));
    let active = ActiveMultiInstance {
        task_type: task_type.clone(),
        mode: spec.mode,
        total_instances,
        next_iteration: 0,
        max_parallelism,
        item_variable: spec.item_variable.clone(),
        items: items.clone(),
        active_iterations: BTreeSet::new(),
        completed_iterations: BTreeSet::new(),
        iteration_outputs: BTreeMap::new(),
        iteration_scopes: BTreeMap::new(),
    };
    routing.start_multi_instance(node_id, active)?;
    events.push(DomainEvent::MultiInstanceStarted {
        node_id: node_id.clone(),
        task_type: task_type.clone(),
        mode: spec.mode,
        total_instances,
        max_parallelism,
        item_variable: spec.item_variable.clone(),
        items,
        occurred_at_epoch_ms,
    });

    if total_instances == 0 {
        routing.finish_multi_instance(node_id);
        events.push(DomainEvent::MultiInstanceCompleted {
            node_id: node_id.clone(),
            completion_condition_satisfied: false,
            cancelled_iterations: Vec::new(),
            occurred_at_epoch_ms,
        });
        return Ok(true);
    }
    for _ in 0..max_parallelism {
        let (iteration, task_type, item) = routing.activate_next_multi_instance(node_id)?;
        events.push(DomainEvent::MultiInstanceIterationActivated {
            node_id: node_id.clone(),
            task_type,
            iteration,
            item,
            occurred_at_epoch_ms,
        });
    }
    Ok(false)
}

fn materialize_multi_instance<V: VariableLookup + ?Sized>(
    node_id: &NodeId,
    spec: &MultiInstanceDefinition,
    variables: &V,
) -> Result<(u32, Vec<WorkflowValue>), DomainError> {
    let items = if let Some(expression) = &spec.collection_expression {
        let variable = expression_variable(expression);
        match variables.get_variable(variable) {
            Some(WorkflowValue::List(items)) if items.iter().all(WorkflowValue::is_scalar) => {
                items.clone()
            }
            Some(value) => {
                return Err(DomainError::MultiInstanceCollectionTypeMismatch {
                    node: node_id.clone(),
                    actual: value.type_name(),
                });
            }
            None => {
                return Err(DomainError::MultiInstanceInputMissing {
                    node: node_id.clone(),
                    expression: expression.clone(),
                });
            }
        }
    } else {
        Vec::new()
    };
    let collection_count =
        u32::try_from(items.len()).map_err(|_| DomainError::TokenCountOverflow(node_id.clone()))?;
    let cardinality = spec
        .cardinality_expression
        .as_deref()
        .map(|expression| resolve_cardinality(node_id, expression, variables))
        .transpose()?;
    if spec.collection_expression.is_some()
        && let Some(cardinality) = cardinality
        && cardinality != collection_count
    {
        return Err(DomainError::MultiInstanceCardinalityMismatch {
            node: node_id.clone(),
            collection_count,
            cardinality,
        });
    }
    Ok((cardinality.unwrap_or(collection_count), items))
}

fn resolve_cardinality<V: VariableLookup + ?Sized>(
    node_id: &NodeId,
    expression: &str,
    variables: &V,
) -> Result<u32, DomainError> {
    let value = expression
        .trim()
        .parse::<i64>()
        .ok()
        .or_else(|| match variables.get_variable(expression_variable(expression)) {
            Some(WorkflowValue::Integer(value)) => Some(*value),
            _ => None,
        })
        .ok_or_else(|| DomainError::InvalidMultiInstanceCardinality {
            node: node_id.clone(),
            expression: expression.to_owned(),
        })?;
    u32::try_from(value).map_err(|_| DomainError::InvalidMultiInstanceCardinality {
        node: node_id.clone(),
        expression: expression.to_owned(),
    })
}

fn expression_variable(expression: &str) -> &str {
    let trimmed = expression.trim();
    trimmed
        .strip_prefix("${")
        .and_then(|value| value.strip_suffix('}'))
        .unwrap_or(trimmed)
        .trim()
}

pub(super) fn arm_boundary_events(
    definition: &WorkflowDefinition,
    node_id: &NodeId,
    routing: &mut RoutingState,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<(), DomainError> {
    for boundary in definition.boundary_events(node_id) {
        routing.arm_boundary(
            boundary.id.clone(),
            ActiveBoundarySubscription {
                attached_node_id: node_id.clone(),
                target_node_id: boundary.target.clone(),
                cancel_activity: boundary.cancel_activity,
                trigger: boundary.trigger.clone(),
                armed_at_epoch_ms: occurred_at_epoch_ms,
            },
        )?;
        events.push(DomainEvent::BoundaryEventArmed {
            boundary_event_id: boundary.id.clone(),
            attached_node_id: node_id.clone(),
            target_node_id: boundary.target.clone(),
            cancel_activity: boundary.cancel_activity,
            trigger: boundary.trigger.clone(),
            occurred_at_epoch_ms,
        });
    }
    Ok(())
}

pub(super) fn disarm_boundary_events(
    node_id: &NodeId,
    routing: &mut RoutingState,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) {
    let boundary_event_ids = routing.disarm_boundaries(node_id);
    if !boundary_event_ids.is_empty() {
        events.push(DomainEvent::BoundaryEventsDisarmed {
            attached_node_id: node_id.clone(),
            boundary_event_ids,
            occurred_at_epoch_ms,
        });
    }
}

/// Evaluates whether a node's `StandardLoopCharacteristics` with `test_before == true`
/// permits entering the next iteration, or should skip straight to `next`.
pub(super) fn standard_loop_allows_entry(
    spec: &StandardLoopDefinition,
    completed_iterations: u32,
    variables: &BTreeMap<String, WorkflowValue>,
    routing: &RoutingState,
    scope_id: Option<&ScopeInstanceId>,
    configuration: &ResolvedConfigSnapshot,
) -> Result<bool, DomainError> {
    if !spec.test_before {
        return Ok(true);
    }
    let effective_max = spec.loop_maximum.map_or(
        configuration.engine.max_loop_iterations,
        |m| m.min(configuration.engine.max_loop_iterations),
    );
    if completed_iterations >= effective_max {
        return Ok(false);
    }
    let Some(condition) = &spec.loop_condition else {
        return Ok(true);
    };
    let mut overlay = BTreeMap::new();
    overlay.insert(
        "loopCounter".to_owned(),
        WorkflowValue::Integer(i64::from(completed_iterations)),
    );
    let scoped = ScopedVariableView::new(variables, &routing.active_scopes, scope_id);
    let view = OverlayVariableView::new(&overlay, &scoped);
    eval_feel_bool(
        condition,
        &view,
        configuration.engine.max_expression_eval_steps,
    )
}

#[allow(clippy::too_many_arguments)]
fn maybe_repeat_standard_loop(
    definition: &WorkflowDefinition,
    node_id: &NodeId,
    scope_id: Option<&ScopeInstanceId>,
    variables: &BTreeMap<String, WorkflowValue>,
    routing: &mut RoutingState,
    configuration: &ResolvedConfigSnapshot,
    agenda: &mut ExecutionAgenda,
) -> Result<bool, DomainError> {
    let Some(spec) = definition
        .node_execution_metadata(node_id)
        .and_then(|meta| meta.standard_loop.as_ref())
    else {
        return Ok(false);
    };
    let completed_iterations = routing.node_loop_counts.get(node_id).copied().unwrap_or(1);
    let effective_max = spec.loop_maximum.map_or(
        configuration.engine.max_loop_iterations,
        |m| m.min(configuration.engine.max_loop_iterations),
    );
    if completed_iterations >= effective_max {
        routing.node_loop_counts.remove(node_id);
        return Ok(false);
    }
    let should_repeat = if let Some(condition) = &spec.loop_condition {
        let mut overlay = BTreeMap::new();
        overlay.insert(
            "loopCounter".to_owned(),
            WorkflowValue::Integer(i64::from(completed_iterations)),
        );
        let scoped = ScopedVariableView::new(variables, &routing.active_scopes, scope_id);
        let view = OverlayVariableView::new(&overlay, &scoped);
        eval_feel_bool(
            condition,
            &view,
            configuration.engine.max_expression_eval_steps,
        )?
    } else {
        true
    };
    if should_repeat {
        agenda.plan(AgendaOperation::ContinueNode {
            node_id: node_id.clone(),
            scope_id: scope_id.cloned(),
        });
        Ok(true)
    } else {
        routing.node_loop_counts.remove(node_id);
        Ok(false)
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn plan_after_activity_completion(
    definition: &WorkflowDefinition,
    completed_node_id: &NodeId,
    next: &NodeId,
    scope_id: Option<ScopeInstanceId>,
    variables: &BTreeMap<String, WorkflowValue>,
    routing: &mut RoutingState,
    agenda: &mut ExecutionAgenda,
    max_expr_steps: u32,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<(), DomainError> {
    if let Some(owner_scope_node) = definition.owner_scope_id(completed_node_id)
        && owner_scope_node == next
        && matches!(definition.node(owner_scope_node)?, Node::AdHocSubProcess { .. })
    {
        if let Some(ad_hoc) = routing.active_ad_hoc_subprocesses.get_mut(owner_scope_node) {
            ad_hoc.active_activities.remove(completed_node_id);
            ad_hoc.completed_activities.insert(completed_node_id.clone());
        }
        maybe_complete_ad_hoc_by_condition(
            definition,
            owner_scope_node,
            variables,
            routing,
            agenda,
            max_expr_steps,
            occurred_at_epoch_ms,
            events,
        )?;
        return Ok(());
    }
    agenda.plan(AgendaOperation::ContinueNode {
        node_id: next.clone(),
        scope_id,
    });
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn maybe_complete_ad_hoc_by_condition(
    definition: &WorkflowDefinition,
    ad_hoc_node_id: &NodeId,
    variables: &BTreeMap<String, WorkflowValue>,
    routing: &mut RoutingState,
    agenda: &mut ExecutionAgenda,
    max_expr_steps: u32,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<bool, DomainError> {
    let Node::AdHocSubProcess {
        next,
        cancel_remaining_instances,
        completion_condition,
        ..
    } = definition.node(ad_hoc_node_id)?
    else {
        return Ok(false);
    };
    let Some(condition) = completion_condition else {
        return Ok(false);
    };
    let Some(active) = routing.active_ad_hoc_subprocesses.get(ad_hoc_node_id) else {
        return Ok(false);
    };
    let scope_id = active.scope_instance_id.clone();
    let satisfied = {
        let scoped = ScopedVariableView::new(variables, &routing.active_scopes, Some(&scope_id));
        match eval_feel_bool(condition, &scoped, max_expr_steps) {
            Ok(value) => value,
            Err(DomainError::GuardVariableMissing(_)) => false,
            Err(error) => return Err(error),
        }
    };
    if !satisfied {
        return Ok(false);
    }
    finish_ad_hoc_subprocess(
        definition,
        ad_hoc_node_id,
        next,
        *cancel_remaining_instances,
        routing,
        agenda,
        occurred_at_epoch_ms,
        events,
    )?;
    Ok(true)
}

#[allow(clippy::too_many_arguments)]
fn finish_ad_hoc_subprocess(
    definition: &WorkflowDefinition,
    ad_hoc_node_id: &NodeId,
    next: &NodeId,
    cancel_remaining_instances: bool,
    routing: &mut RoutingState,
    agenda: &mut ExecutionAgenda,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<(), DomainError> {
    let active = routing
        .active_ad_hoc_subprocesses
        .get(ad_hoc_node_id)
        .cloned()
        .ok_or_else(|| DomainError::AdHocSubProcessNotActive(ad_hoc_node_id.clone()))?;
    if !active.active_activities.is_empty() && !cancel_remaining_instances {
        return Err(DomainError::AdHocActivitiesStillActive(
            ad_hoc_node_id.clone(),
        ));
    }
    let cancelled_activity_ids: Vec<NodeId> = active.active_activities.into_iter().collect();
    if !cancelled_activity_ids.is_empty() {
        cancel_scope_children(
            definition,
            routing,
            &active.scope_instance_id,
            &format!("adhoc-complete:{ad_hoc_node_id}"),
            occurred_at_epoch_ms,
            events,
        )?;
    }
    routing.active_ad_hoc_subprocesses.remove(ad_hoc_node_id);
    let completed_scope = routing.complete_scope(&active.scope_instance_id, ad_hoc_node_id)?;
    disarm_boundary_events(ad_hoc_node_id, routing, occurred_at_epoch_ms, events);
    events.push(DomainEvent::AdHocSubProcessCompleted {
        ad_hoc_node_id: ad_hoc_node_id.clone(),
        scope_instance_id: active.scope_instance_id.clone(),
        cancelled_activity_ids,
        occurred_at_epoch_ms,
    });
    events.push(DomainEvent::ScopeCompleted {
        scope_instance_id: active.scope_instance_id,
        scope_node_id: ad_hoc_node_id.clone(),
        end_node_id: ad_hoc_node_id.clone(),
        occurred_at_epoch_ms,
    });
    emit_node_listeners(
        definition,
        ad_hoc_node_id,
        ListenerEvent::NodeEnd,
        occurred_at_epoch_ms,
        events,
    );
    agenda.plan(AgendaOperation::ContinueNode {
        node_id: next.clone(),
        scope_id: completed_scope.parent_scope_instance_id,
    });
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn activate_ad_hoc_activity_decision(
    definition: &WorkflowDefinition,
    state: &InstanceState,
    ad_hoc_node_id: &NodeId,
    activity_node_id: &NodeId,
    input_variables: &BTreeMap<String, WorkflowValue>,
    context: DecisionContext<'_>,
    occurred_at_epoch_ms: u64,
) -> Result<Vec<DomainEvent>, DomainError> {
    let Node::AdHocSubProcess {
        activities,
        ordering,
        ..
    } = definition.node(ad_hoc_node_id)?
    else {
        return Err(DomainError::AdHocSubProcessNotActive(
            ad_hoc_node_id.clone(),
        ));
    };
    if !activities.contains(activity_node_id) {
        return Err(DomainError::AdHocActivityNotInSubProcess {
            ad_hoc: ad_hoc_node_id.clone(),
            activity: activity_node_id.clone(),
        });
    }
    let active = state
        .active_ad_hoc_subprocesses
        .get(ad_hoc_node_id)
        .ok_or_else(|| DomainError::AdHocSubProcessNotActive(ad_hoc_node_id.clone()))?;
    if *ordering == AdHocOrdering::Sequential && !active.active_activities.is_empty() {
        return Err(DomainError::AdHocSequentialActivityInProgress(
            ad_hoc_node_id.clone(),
        ));
    }
    let scope_id = active.scope_instance_id.clone();
    let mut routing = RoutingState::from(state);
    let mut variables = state_variables_with_context(state, context.variables);
    let mut events = Vec::new();
    let mut agenda = ExecutionAgenda::new();
    if !input_variables.is_empty() {
        for (name, value) in input_variables {
            write_scoped_variable(
                &mut variables,
                &mut routing.active_scopes,
                Some(&scope_id),
                name.clone(),
                value.clone(),
                true,
            )?;
            agenda.record_changed_variable(name.clone());
        }
        events.push(DomainEvent::VariablesUpdated {
            scope_instance_id: Some(scope_id.clone()),
            variables: input_variables.clone(),
            local: true,
            occurred_at_epoch_ms,
        });
    }
    if let Some(ad_hoc) = routing.active_ad_hoc_subprocesses.get_mut(ad_hoc_node_id) {
        ad_hoc.active_activities.insert(activity_node_id.clone());
    }
    events.push(DomainEvent::AdHocActivityActivated {
        ad_hoc_node_id: ad_hoc_node_id.clone(),
        scope_instance_id: scope_id.clone(),
        activity_node_id: activity_node_id.clone(),
        occurred_at_epoch_ms,
    });
    agenda.plan(AgendaOperation::ContinueNode {
        node_id: activity_node_id.clone(),
        scope_id: Some(scope_id),
    });
    events.extend(run_agenda(
        definition,
        &mut agenda,
        &mut variables,
        &mut routing,
        context.configuration,
        state.root_instance_id.as_ref(),
        state.sequence,
        occurred_at_epoch_ms,
    )?);
    Ok(events)
}

fn complete_ad_hoc_subprocess_decision(
    definition: &WorkflowDefinition,
    state: &InstanceState,
    ad_hoc_node_id: &NodeId,
    context: DecisionContext<'_>,
    occurred_at_epoch_ms: u64,
) -> Result<Vec<DomainEvent>, DomainError> {
    let Node::AdHocSubProcess {
        next,
        cancel_remaining_instances,
        ..
    } = definition.node(ad_hoc_node_id)?
    else {
        return Err(DomainError::AdHocSubProcessNotActive(
            ad_hoc_node_id.clone(),
        ));
    };
    let mut routing = RoutingState::from(state);
    let mut variables = state_variables_with_context(state, context.variables);
    let mut events = Vec::new();
    let mut agenda = ExecutionAgenda::new();
    finish_ad_hoc_subprocess(
        definition,
        ad_hoc_node_id,
        next,
        *cancel_remaining_instances,
        &mut routing,
        &mut agenda,
        occurred_at_epoch_ms,
        &mut events,
    )?;
    events.extend(run_agenda(
        definition,
        &mut agenda,
        &mut variables,
        &mut routing,
        context.configuration,
        state.root_instance_id.as_ref(),
        state.sequence,
        occurred_at_epoch_ms,
    )?);
    Ok(events)
}

