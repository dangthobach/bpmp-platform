use std::collections::{BTreeMap, BTreeSet};

use crate::agenda::{
    AgendaOperation, ExecutionAgenda, ScopedVariableView, has_reachable_active_work_for_join,
    write_scoped_variable,
};
use crate::feel::{VariableLookup, eval_feel, eval_feel_bool};
use crate::{InstanceId, NodeId, ResolvedConfigSnapshot, ScopeInstanceId, TaskType};

use super::decide::{
    active_scope_in_routing, arm_boundary_events, arm_event_subprocesses,
    cancel_root_work_for_event_subprocess, cancel_scope_children, disarm_boundary_events,
    emit_node_listeners, emit_process_listeners, fire_subscription,
    maybe_complete_ad_hoc_by_condition, standard_loop_allows_entry, start_multi_instance,
};
use super::errors::DomainError;
use super::types::{
    ActiveAdHocSubProcess, ActiveBoundarySubscription, ActiveChildWorkflow, ActiveExecutionScope,
    ActiveMultiInstance, BooleanExpression, BoundaryEventDefinition, BoundaryTrigger,
    CollectOperator, ComparisonOperator, DecisionRule, DecisionTable, DomainEvent, EndEventKind,
    GuardExpression, GuardedTransition, HitPolicy, InstanceState, ListenerEvent, Node,
    PendingGatewayJoin, ThrowEventTrigger, UnaryTest, WorkflowDefinition, WorkflowValue,
};

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub(super) fn run_agenda(
    definition: &WorkflowDefinition,
    agenda: &mut ExecutionAgenda,
    variables: &mut BTreeMap<String, WorkflowValue>,
    routing: &mut RoutingState,
    configuration: &ResolvedConfigSnapshot,
    root_instance_id: Option<&InstanceId>,
    base_sequence: u64,
    occurred_at_epoch_ms: u64,
) -> Result<Vec<DomainEvent>, DomainError> {
    let mut events = Vec::new();
    let max_steps = definition
        .nodes
        .len()
        .saturating_mul(4)
        .max(16)
        .saturating_add(configuration.engine.max_loop_iterations as usize);
    let mut steps = 0_usize;
    let max_expr_steps = configuration.engine.max_expression_eval_steps;

    loop {
        while let Some(operation) = agenda.pop_next() {
            steps = steps.saturating_add(1);
            if steps > max_steps {
                return Err(DomainError::AutomaticTransitionLimitExceeded(
                    definition.start_node.clone(),
                ));
            }
            match operation {
                AgendaOperation::ContinueNode {
                    node_id: current,
                    scope_id: current_scope_instance_id,
                } => {
                    let visits = routing.record_node_visit(&current);
                    if visits > configuration.engine.max_loop_iterations {
                        return Err(DomainError::LoopIterationLimitExceeded {
                            node: current,
                            configured_limit: configuration.engine.max_loop_iterations,
                        });
                    }
                    // StandardLoopCharacteristics pre-test (`test_before == true`):
                    // if the condition is false or loop_maximum is already reached, skip directly to `next`.
                    if let Some(loop_spec) = definition
                        .node_execution_metadata(&current)
                        .and_then(|meta| meta.standard_loop.as_ref())
                        && loop_spec.test_before
                    {
                        let completed_before = visits.saturating_sub(1);
                        let allowed = standard_loop_allows_entry(
                            loop_spec,
                            completed_before,
                            variables,
                            routing,
                            current_scope_instance_id.as_ref(),
                            configuration,
                        )?;
                        if !allowed {
                            routing.node_loop_counts.remove(&current);
                            if let Some(next_node) = match definition.node(&current)? {
                                Node::ServiceTask { next, .. }
                                | Node::UserTask { next, .. }
                                | Node::ScriptTask { next, .. }
                                | Node::CallActivity { next, .. }
                                | Node::SubProcess { next, .. }
                                | Node::Transaction { next, .. }
                                | Node::ManualTask { next } => Some(next.clone()),
                                _ => None,
                            } {
                                agenda.plan(AgendaOperation::ContinueNode {
                                    node_id: next_node,
                                    scope_id: current_scope_instance_id,
                                });
                                continue;
                            }
                        }
                    }
                    match definition.node(&current)? {
                        Node::ServiceTask { task_type, next } => {
                            emit_node_listeners(
                                definition,
                                &current,
                                ListenerEvent::NodeStart,
                                occurred_at_epoch_ms,
                                &mut events,
                            );
                            if let Some(spec) = definition
                                .node_execution_metadata(&current)
                                .and_then(|metadata| metadata.multi_instance.as_ref())
                            {
                                let completed = start_multi_instance(
                                    &current,
                                    task_type,
                                    spec,
                                    variables,
                                    current_scope_instance_id.as_ref(),
                                    routing,
                                    configuration,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                )?;
                                if completed {
                                    agenda.plan(AgendaOperation::ContinueNode {
                                        node_id: next.clone(),
                                        scope_id: current_scope_instance_id,
                                    });
                                } else {
                                    arm_boundary_events(
                                        definition,
                                        &current,
                                        routing,
                                        occurred_at_epoch_ms,
                                        &mut events,
                                    )?;
                                }
                            } else {
                                routing.activate_task(&current)?;
                                events.push(DomainEvent::ServiceTaskActivated {
                                    node_id: current.clone(),
                                    task_type: task_type.clone(),
                                    occurred_at_epoch_ms,
                                });
                                arm_boundary_events(
                                    definition,
                                    &current,
                                    routing,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                )?;
                            }
                        }
                        Node::UserTask {
                            task_type,
                            assignment_policy_ref,
                            form_key,
                            result_variable: _,
                            next,
                        } => {
                            emit_node_listeners(
                                definition,
                                &current,
                                ListenerEvent::NodeStart,
                                occurred_at_epoch_ms,
                                &mut events,
                            );
                            if let Some(spec) = definition
                                .node_execution_metadata(&current)
                                .and_then(|metadata| metadata.multi_instance.as_ref())
                            {
                                let completed = start_multi_instance(
                                    &current,
                                    task_type,
                                    spec,
                                    variables,
                                    current_scope_instance_id.as_ref(),
                                    routing,
                                    configuration,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                )?;
                                if completed {
                                    agenda.plan(AgendaOperation::ContinueNode {
                                        node_id: next.clone(),
                                        scope_id: current_scope_instance_id,
                                    });
                                } else {
                                    arm_boundary_events(
                                        definition,
                                        &current,
                                        routing,
                                        occurred_at_epoch_ms,
                                        &mut events,
                                    )?;
                                }
                            } else {
                                routing.activate_task(&current)?;
                                events.push(DomainEvent::UserTaskActivated {
                                    node_id: current.clone(),
                                    task_type: task_type.clone(),
                                    assignment_policy_ref: assignment_policy_ref.clone(),
                                    form_key: form_key.clone(),
                                    occurred_at_epoch_ms,
                                });
                                emit_node_listeners(
                                    definition,
                                    &current,
                                    ListenerEvent::TaskCreate,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                );
                                arm_boundary_events(
                                    definition,
                                    &current,
                                    routing,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                )?;
                            }
                        }
                        Node::ScriptTask {
                            task_type,
                            implementation_ref,
                            implementation_version,
                            next,
                        } => {
                            if let Some(spec) = definition
                                .node_execution_metadata(&current)
                                .and_then(|metadata| metadata.multi_instance.as_ref())
                            {
                                let completed = start_multi_instance(
                                    &current,
                                    task_type,
                                    spec,
                                    variables,
                                    current_scope_instance_id.as_ref(),
                                    routing,
                                    configuration,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                )?;
                                if completed {
                                    agenda.plan(AgendaOperation::ContinueNode {
                                        node_id: next.clone(),
                                        scope_id: current_scope_instance_id,
                                    });
                                } else {
                                    arm_boundary_events(
                                        definition,
                                        &current,
                                        routing,
                                        occurred_at_epoch_ms,
                                        &mut events,
                                    )?;
                                }
                            } else {
                                routing.activate_task(&current)?;
                                events.push(DomainEvent::ScriptTaskActivated {
                                    node_id: current.clone(),
                                    task_type: task_type.clone(),
                                    implementation_ref: implementation_ref.clone(),
                                    implementation_version: implementation_version.clone(),
                                    occurred_at_epoch_ms,
                                });
                                arm_boundary_events(
                                    definition,
                                    &current,
                                    routing,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                )?;
                            }
                        }
                        Node::CallActivity {
                            called_workflow,
                            called_version,
                            input_mappings,
                            next,
                            ..
                        } => {
                            let task_type = TaskType::new(match called_version {
                                Some(version) => format!("call:{called_workflow}@{version}"),
                                None => format!("call:{called_workflow}"),
                            })
                            .expect("validated call activity produces a non-empty task type");
                            if let Some(spec) = definition
                                .node_execution_metadata(&current)
                                .and_then(|metadata| metadata.multi_instance.as_ref())
                            {
                                let completed = start_multi_instance(
                                    &current,
                                    &task_type,
                                    spec,
                                    variables,
                                    current_scope_instance_id.as_ref(),
                                    routing,
                                    configuration,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                )?;
                                if completed {
                                    agenda.plan(AgendaOperation::ContinueNode {
                                        node_id: next.clone(),
                                        scope_id: current_scope_instance_id,
                                    });
                                } else {
                                    arm_boundary_events(
                                        definition,
                                        &current,
                                        routing,
                                        occurred_at_epoch_ms,
                                        &mut events,
                                    )?;
                                }
                            } else {
                                let input_variables = {
                                    let scoped_vars = ScopedVariableView::new(
                                        variables,
                                        &routing.active_scopes,
                                        current_scope_instance_id.as_ref(),
                                    );
                                    if input_mappings.is_empty() {
                                        scoped_vars.flatten()
                                    } else {
                                        let mut mapped = BTreeMap::new();
                                        for mapping in input_mappings {
                                            let val = eval_feel(
                                                &mapping.source_expr,
                                                &scoped_vars,
                                                max_expr_steps,
                                            )?;
                                            mapped.insert(mapping.target_variable.clone(), val);
                                        }
                                        mapped
                                    }
                                };
                                let child_seq = base_sequence
                                    .saturating_add(events.len() as u64)
                                    .saturating_add(1);
                                let child_instance_id = InstanceId::new(format!(
                                    "call-{current}-seq-{child_seq}"
                                ))
                                .map_err(|_| {
                                    DomainError::InvalidScopeInstanceIdentity(current.clone())
                                })?;
                                routing.activate_task(&current)?;
                                routing.active_child_workflows.insert(
                                    current.clone(),
                                    ActiveChildWorkflow {
                                        child_instance_id: child_instance_id.clone(),
                                        called_workflow: called_workflow.clone(),
                                        called_version: called_version.clone(),
                                    },
                                );
                                events.push(DomainEvent::ChildWorkflowRequested {
                                    node_id: current.clone(),
                                    called_workflow: called_workflow.clone(),
                                    called_version: called_version.clone(),
                                    child_instance_id,
                                    root_instance_id: root_instance_id.cloned(),
                                    input_variables,
                                    occurred_at_epoch_ms,
                                });
                                arm_boundary_events(
                                    definition,
                                    &current,
                                    routing,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                )?;
                            }
                        }
                        Node::DecisionTask {
                            decision_table_id,
                            next,
                        } => {
                            let outputs = {
                                let scoped_vars = ScopedVariableView::new(
                                    variables,
                                    &routing.active_scopes,
                                    current_scope_instance_id.as_ref(),
                                );
                                evaluate_decision_table(
                                    definition
                                        .decision_tables
                                        .get(decision_table_id)
                                        .ok_or_else(|| {
                                            DomainError::MissingDecisionTable(
                                                decision_table_id.clone(),
                                            )
                                        })?,
                                    &scoped_vars,
                                )?
                            };
                            for (name, value) in &outputs {
                                write_scoped_variable(
                                    variables,
                                    &mut routing.active_scopes,
                                    current_scope_instance_id.as_ref(),
                                    name.clone(),
                                    value.clone(),
                                    false,
                                )?;
                                agenda.record_changed_variable(name.clone());
                            }
                            events.push(DomainEvent::DecisionTaskEvaluated {
                                node_id: current,
                                decision_table_id: decision_table_id.clone(),
                                outputs,
                                occurred_at_epoch_ms,
                            });
                            agenda.plan(AgendaOperation::ContinueNode {
                                node_id: next.clone(),
                                scope_id: current_scope_instance_id,
                            });
                        }
                        Node::End => {
                            agenda.plan_front(AgendaOperation::EndExecution {
                                node_id: current,
                                scope_id: current_scope_instance_id,
                            });
                        }
                        Node::Start { next } => {
                            if definition.owner_scope_id(&current).is_none()
                                || current_scope_instance_id.is_none()
                            {
                                return Err(DomainError::TransitionToStartNode(current));
                            }
                            agenda.plan(AgendaOperation::ContinueNode {
                                node_id: next.clone(),
                                scope_id: current_scope_instance_id,
                            });
                        }
                        Node::ExclusiveGateway { transitions, .. } => {
                            let target = {
                                let scoped_vars = ScopedVariableView::new(
                                    variables,
                                    &routing.active_scopes,
                                    current_scope_instance_id.as_ref(),
                                );
                                select_transition(
                                    &current,
                                    transitions,
                                    &scoped_vars,
                                    max_expr_steps,
                                )?
                                .clone()
                            };
                            agenda.plan(AgendaOperation::ContinueNode {
                                node_id: target,
                                scope_id: current_scope_instance_id,
                            });
                        }
                        Node::ParallelSplit { targets, join } => {
                            routing.open_join(join, targets.len())?;
                            events.push(DomainEvent::GatewaySplitActivated {
                                gateway_id: current,
                                join_gateway_id: Some(join.clone()),
                                selected_targets: targets.clone(),
                                occurred_at_epoch_ms,
                            });
                            for target in targets {
                                agenda.plan(AgendaOperation::ContinueNode {
                                    node_id: target.clone(),
                                    scope_id: current_scope_instance_id.clone(),
                                });
                            }
                        }
                        Node::InclusiveSplit {
                            transitions, join, ..
                        } => {
                            let selected = {
                                let scoped_vars = ScopedVariableView::new(
                                    variables,
                                    &routing.active_scopes,
                                    current_scope_instance_id.as_ref(),
                                );
                                select_transitions(
                                    &current,
                                    transitions,
                                    &scoped_vars,
                                    max_expr_steps,
                                )?
                            };
                            if let Some(join_id) = join {
                                routing.open_join(join_id, selected.len())?;
                            }
                            events.push(DomainEvent::GatewaySplitActivated {
                                gateway_id: current,
                                join_gateway_id: join.clone(),
                                selected_targets: selected.clone(),
                                occurred_at_epoch_ms,
                            });
                            for target in selected {
                                agenda.plan(AgendaOperation::ContinueNode {
                                    node_id: target,
                                    scope_id: current_scope_instance_id.clone(),
                                });
                            }
                        }
                        Node::ParallelJoin { next, .. } => {
                            let complete = routing.arrive(&current)?;
                            events.push(DomainEvent::GatewayTokenArrived {
                                gateway_id: current.clone(),
                                occurred_at_epoch_ms,
                            });
                            if complete {
                                routing.close_join(&current);
                                events.push(DomainEvent::GatewayJoined {
                                    gateway_id: current,
                                    occurred_at_epoch_ms,
                                });
                                agenda.plan(AgendaOperation::ContinueNode {
                                    node_id: next.clone(),
                                    scope_id: current_scope_instance_id,
                                });
                            }
                        }
                        Node::InclusiveJoin { split, next } => {
                            if split.is_some() {
                                let complete = routing.arrive(&current)?;
                                events.push(DomainEvent::GatewayTokenArrived {
                                    gateway_id: current.clone(),
                                    occurred_at_epoch_ms,
                                });
                                if complete {
                                    routing.close_join(&current);
                                    events.push(DomainEvent::GatewayJoined {
                                        gateway_id: current,
                                        occurred_at_epoch_ms,
                                    });
                                    agenda.plan(AgendaOperation::ContinueNode {
                                        node_id: next.clone(),
                                        scope_id: current_scope_instance_id,
                                    });
                                }
                            } else {
                                routing.arrive_unstructured(&current)?;
                                events.push(DomainEvent::GatewayTokenArrived {
                                    gateway_id: current,
                                    occurred_at_epoch_ms,
                                });
                            }
                        }
                        Node::SubProcess { start, next, .. }
                        | Node::Transaction { start, next, .. } => {
                            if let Some(spec) = definition
                                .node_execution_metadata(&current)
                                .and_then(|metadata| metadata.multi_instance.as_ref())
                            {
                                let task_type = TaskType::new(current.as_str()).map_err(|_| {
                                    DomainError::InvalidMultiInstance {
                                        node: current.clone(),
                                        detail: "multi-instance subprocess id is not a valid task type".into(),
                                    }
                                })?;
                                let completed = start_multi_instance(
                                    &current,
                                    &task_type,
                                    spec,
                                    variables,
                                    current_scope_instance_id.as_ref(),
                                    routing,
                                    configuration,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                )?;
                                if completed {
                                    agenda.plan(AgendaOperation::ContinueNode {
                                        node_id: next.clone(),
                                        scope_id: current_scope_instance_id,
                                    });
                                } else {
                                    arm_boundary_events(
                                        definition,
                                        &current,
                                        routing,
                                        occurred_at_epoch_ms,
                                        &mut events,
                                    )?;
                                }
                                continue;
                            }
                            emit_node_listeners(
                                definition,
                                &current,
                                ListenerEvent::NodeStart,
                                occurred_at_epoch_ms,
                                &mut events,
                            );
                            let (scope_instance_id, invocation) = routing.enter_scope(
                                &current,
                                start,
                                current_scope_instance_id.clone(),
                            )?;
                            events.push(DomainEvent::ScopeEntered {
                                scope_instance_id: scope_instance_id.clone(),
                                scope_node_id: current.clone(),
                                start_node_id: start.clone(),
                                parent_scope_instance_id: current_scope_instance_id,
                                invocation,
                                occurred_at_epoch_ms,
                            });
                            arm_boundary_events(
                                definition,
                                &current,
                                routing,
                                occurred_at_epoch_ms,
                                &mut events,
                            )?;
                            arm_event_subprocesses(
                                definition,
                                Some(&current),
                                &current,
                                routing,
                                occurred_at_epoch_ms,
                                &mut events,
                            )?;
                            agenda.plan(AgendaOperation::ContinueNode {
                                node_id: start.clone(),
                                scope_id: Some(scope_instance_id),
                            });
                        }
                        Node::AdHocSubProcess { .. } => {
                            emit_node_listeners(
                                definition,
                                &current,
                                ListenerEvent::NodeStart,
                                occurred_at_epoch_ms,
                                &mut events,
                            );
                            let (scope_instance_id, invocation) = routing.enter_scope(
                                &current,
                                &current,
                                current_scope_instance_id.clone(),
                            )?;
                            events.push(DomainEvent::ScopeEntered {
                                scope_instance_id: scope_instance_id.clone(),
                                scope_node_id: current.clone(),
                                start_node_id: current.clone(),
                                parent_scope_instance_id: current_scope_instance_id,
                                invocation,
                                occurred_at_epoch_ms,
                            });
                            routing.active_ad_hoc_subprocesses.insert(
                                current.clone(),
                                ActiveAdHocSubProcess {
                                    scope_instance_id: scope_instance_id.clone(),
                                    active_activities: BTreeSet::new(),
                                    completed_activities: BTreeSet::new(),
                                },
                            );
                            events.push(DomainEvent::AdHocSubProcessEntered {
                                node_id: current.clone(),
                                scope_instance_id,
                                occurred_at_epoch_ms,
                            });
                            arm_boundary_events(
                                definition,
                                &current,
                                routing,
                                occurred_at_epoch_ms,
                                &mut events,
                            )?;
                            arm_event_subprocesses(
                                definition,
                                Some(&current),
                                &current,
                                routing,
                                occurred_at_epoch_ms,
                                &mut events,
                            )?;
                            let _ = maybe_complete_ad_hoc_by_condition(
                                definition,
                                &current,
                                variables,
                                routing,
                                agenda,
                                max_expr_steps,
                                occurred_at_epoch_ms,
                                &mut events,
                            )?;
                        }
                        Node::EventSubProcess { start, .. } => {
                            emit_node_listeners(
                                definition,
                                &current,
                                ListenerEvent::NodeStart,
                                occurred_at_epoch_ms,
                                &mut events,
                            );
                            let (scope_instance_id, invocation) = routing.enter_scope(
                                &current,
                                start,
                                current_scope_instance_id.clone(),
                            )?;
                            events.push(DomainEvent::ScopeEntered {
                                scope_instance_id: scope_instance_id.clone(),
                                scope_node_id: current.clone(),
                                start_node_id: start.clone(),
                                parent_scope_instance_id: current_scope_instance_id,
                                invocation,
                                occurred_at_epoch_ms,
                            });
                            arm_boundary_events(
                                definition,
                                &current,
                                routing,
                                occurred_at_epoch_ms,
                                &mut events,
                            )?;
                            agenda.plan(AgendaOperation::ContinueNode {
                                node_id: start.clone(),
                                scope_id: Some(scope_instance_id),
                            });
                        }
                        Node::TypedEnd {
                            kind,
                            code,
                            terminate_all,
                        } => {
                            emit_node_listeners(
                                definition,
                                &current,
                                ListenerEvent::NodeStart,
                                occurred_at_epoch_ms,
                                &mut events,
                            );
                            match kind {
                                EndEventKind::None => {
                                    agenda.plan_front(AgendaOperation::EndExecution {
                                        node_id: current,
                                        scope_id: current_scope_instance_id,
                                    });
                                }
                                EndEventKind::Terminate => {
                                    if !*terminate_all
                                        && let Some(owner_scope_id) =
                                            definition.owner_scope_id(&current)
                                    {
                                        let scope_instance_id = current_scope_instance_id
                                            .ok_or_else(|| {
                                                DomainError::ScopeContextMissing(current.clone())
                                            })?;
                                        cancel_scope_children(
                                            definition,
                                            routing,
                                            &scope_instance_id,
                                            &format!("terminate:{current}"),
                                            occurred_at_epoch_ms,
                                            &mut events,
                                        )?;
                                        agenda.plan_front(AgendaOperation::EndExecution {
                                            node_id: current,
                                            scope_id: Some(scope_instance_id),
                                        });
                                        let _ = owner_scope_id;
                                    } else {
                                        cancel_root_work_for_event_subprocess(
                                            definition,
                                            routing,
                                            &format!("terminate:{current}"),
                                            occurred_at_epoch_ms,
                                            &mut events,
                                        );
                                        emit_process_listeners(
                                            definition,
                                            ListenerEvent::ProcessEnd,
                                            occurred_at_epoch_ms,
                                            &mut events,
                                        );
                                        events.push(DomainEvent::WorkflowCompleted {
                                            occurred_at_epoch_ms,
                                        });
                                        return Ok(events);
                                    }
                                }
                                EndEventKind::Error => {
                                    agenda.plan_front(AgendaOperation::PropagateError {
                                        from_scope_id: current_scope_instance_id,
                                        origin_node: current,
                                        error_code: code.clone().unwrap_or_default(),
                                    });
                                }
                                EndEventKind::Escalation => {
                                    let escalation_code = code.clone().unwrap_or_default();
                                    let interrupted = propagate_escalation(
                                        definition,
                                        routing,
                                        agenda,
                                        current_scope_instance_id.as_ref(),
                                        &current,
                                        &escalation_code,
                                        occurred_at_epoch_ms,
                                        &mut events,
                                    )?;
                                    if !interrupted {
                                        agenda.plan_front(AgendaOperation::EndExecution {
                                            node_id: current,
                                            scope_id: current_scope_instance_id,
                                        });
                                    }
                                }
                                EndEventKind::Compensation => {
                                    let activity_id = code
                                        .as_deref()
                                        .filter(|c| !c.trim().is_empty())
                                        .map(|c| NodeId::new(c.to_owned()))
                                        .transpose()
                                        .map_err(|_| {
                                            DomainError::UnknownNode(current.clone())
                                        })?;
                                    events.push(DomainEvent::CompensationTriggered {
                                        origin_node_id: current.clone(),
                                        activity_id,
                                        occurred_at_epoch_ms,
                                    });
                                    agenda.plan_front(AgendaOperation::EndExecution {
                                        node_id: current,
                                        scope_id: current_scope_instance_id,
                                    });
                                }
                                EndEventKind::Cancel => {
                                    cancel_enclosing_transaction(
                                        definition,
                                        routing,
                                        agenda,
                                        current_scope_instance_id.as_ref(),
                                        &current,
                                        occurred_at_epoch_ms,
                                        &mut events,
                                    )?;
                                }
                            }
                        }
                        Node::IntermediateCatchEvent { trigger, next } => {
                            emit_node_listeners(
                                definition,
                                &current,
                                ListenerEvent::NodeStart,
                                occurred_at_epoch_ms,
                                &mut events,
                            );
                            let immediate_fire = match trigger {
                                BoundaryTrigger::Conditional { .. } => {
                                    let scoped_vars = ScopedVariableView::new(
                                        variables,
                                        &routing.active_scopes,
                                        current_scope_instance_id.as_ref(),
                                    );
                                    definition
                                        .conditional_expr(&current)
                                        .map(|condition| {
                                            eval_feel_bool(condition, &scoped_vars, max_expr_steps)
                                        })
                                        .transpose()?
                                        .unwrap_or(false)
                                }
                                _ => false,
                            };
                            if immediate_fire {
                                emit_node_listeners(
                                    definition,
                                    &current,
                                    ListenerEvent::NodeEnd,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                );
                                agenda.plan(AgendaOperation::ContinueNode {
                                    node_id: next.clone(),
                                    scope_id: current_scope_instance_id,
                                });
                            } else {
                                routing.arm_boundary(
                                    current.clone(),
                                    ActiveBoundarySubscription {
                                        attached_node_id: current.clone(),
                                        target_node_id: next.clone(),
                                        cancel_activity: true,
                                        trigger: trigger.clone(),
                                        armed_at_epoch_ms: occurred_at_epoch_ms,
                                    },
                                )?;
                                events.push(DomainEvent::BoundaryEventArmed {
                                    boundary_event_id: current.clone(),
                                    attached_node_id: current.clone(),
                                    target_node_id: next.clone(),
                                    cancel_activity: true,
                                    trigger: trigger.clone(),
                                    occurred_at_epoch_ms,
                                });
                            }
                        }
                        Node::ReceiveTask { message_ref, next } => {
                            emit_node_listeners(
                                definition,
                                &current,
                                ListenerEvent::NodeStart,
                                occurred_at_epoch_ms,
                                &mut events,
                            );
                            let trigger = BoundaryTrigger::Message {
                                message_ref: message_ref.clone(),
                            };
                            routing.arm_boundary(
                                current.clone(),
                                ActiveBoundarySubscription {
                                    attached_node_id: current.clone(),
                                    target_node_id: next.clone(),
                                    cancel_activity: true,
                                    trigger: trigger.clone(),
                                    armed_at_epoch_ms: occurred_at_epoch_ms,
                                },
                            )?;
                            events.push(DomainEvent::BoundaryEventArmed {
                                boundary_event_id: current.clone(),
                                attached_node_id: current.clone(),
                                target_node_id: next.clone(),
                                cancel_activity: true,
                                trigger,
                                occurred_at_epoch_ms,
                            });
                            arm_boundary_events(
                                definition,
                                &current,
                                routing,
                                occurred_at_epoch_ms,
                                &mut events,
                            )?;
                        }
                        Node::IntermediateThrowEvent { trigger, next } => {
                            emit_node_listeners(
                                definition,
                                &current,
                                ListenerEvent::NodeStart,
                                occurred_at_epoch_ms,
                                &mut events,
                            );
                            let mut continue_normal = true;
                            match trigger {
                                ThrowEventTrigger::None => {}
                                ThrowEventTrigger::Signal { signal_ref } => {
                                    let broadcast_variables = ScopedVariableView::new(
                                        variables,
                                        &routing.active_scopes,
                                        current_scope_instance_id.as_ref(),
                                    )
                                    .flatten();
                                    events.push(DomainEvent::SignalBroadcasted {
                                        origin_node_id: current.clone(),
                                        signal_ref: signal_ref.clone(),
                                        variables: broadcast_variables,
                                        occurred_at_epoch_ms,
                                    });
                                    let interrupted = deliver_local_signal(
                                        definition,
                                        routing,
                                        agenda,
                                        signal_ref,
                                        occurred_at_epoch_ms,
                                        &mut events,
                                    )?;
                                    if interrupted {
                                        continue_normal = false;
                                    }
                                }
                                ThrowEventTrigger::Escalation { escalation_ref } => {
                                    let interrupted = propagate_escalation(
                                        definition,
                                        routing,
                                        agenda,
                                        current_scope_instance_id.as_ref(),
                                        &current,
                                        escalation_ref,
                                        occurred_at_epoch_ms,
                                        &mut events,
                                    )?;
                                    if interrupted {
                                        continue_normal = false;
                                    }
                                }
                                ThrowEventTrigger::Compensation { activity_id } => {
                                    events.push(DomainEvent::CompensationTriggered {
                                        origin_node_id: current.clone(),
                                        activity_id: activity_id.clone(),
                                        occurred_at_epoch_ms,
                                    });
                                }
                            }
                            if continue_normal {
                                emit_node_listeners(
                                    definition,
                                    &current,
                                    ListenerEvent::NodeEnd,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                );
                                agenda.plan(AgendaOperation::ContinueNode {
                                    node_id: next.clone(),
                                    scope_id: current_scope_instance_id,
                                });
                            }
                        }
                        Node::EventBasedGateway { branches } => {
                            emit_node_listeners(
                                definition,
                                &current,
                                ListenerEvent::NodeStart,
                                occurred_at_epoch_ms,
                                &mut events,
                            );
                            let mut immediate_target = None;
                            {
                                let scoped_vars = ScopedVariableView::new(
                                    variables,
                                    &routing.active_scopes,
                                    current_scope_instance_id.as_ref(),
                                );
                                for branch in branches {
                                    if matches!(branch.trigger, BoundaryTrigger::Conditional { .. })
                                        && let Some(condition) =
                                            definition.conditional_expr(&branch.catch_node_id)
                                        && eval_feel_bool(condition, &scoped_vars, max_expr_steps)?
                                    {
                                        immediate_target = Some(branch.target.clone());
                                        break;
                                    }
                                }
                            }
                            if let Some(target) = immediate_target {
                                emit_node_listeners(
                                    definition,
                                    &current,
                                    ListenerEvent::NodeEnd,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                );
                                agenda.plan(AgendaOperation::ContinueNode {
                                    node_id: target,
                                    scope_id: current_scope_instance_id,
                                });
                            } else {
                                for branch in branches {
                                    routing.arm_boundary(
                                        branch.catch_node_id.clone(),
                                        ActiveBoundarySubscription {
                                            attached_node_id: current.clone(),
                                            target_node_id: branch.target.clone(),
                                            cancel_activity: true,
                                            trigger: branch.trigger.clone(),
                                            armed_at_epoch_ms: occurred_at_epoch_ms,
                                        },
                                    )?;
                                    events.push(DomainEvent::BoundaryEventArmed {
                                        boundary_event_id: branch.catch_node_id.clone(),
                                        attached_node_id: current.clone(),
                                        target_node_id: branch.target.clone(),
                                        cancel_activity: true,
                                        trigger: branch.trigger.clone(),
                                        occurred_at_epoch_ms,
                                    });
                                }
                            }
                        }
                        Node::ManualTask { next } => {
                            emit_node_listeners(
                                definition,
                                &current,
                                ListenerEvent::NodeStart,
                                occurred_at_epoch_ms,
                                &mut events,
                            );
                            emit_node_listeners(
                                definition,
                                &current,
                                ListenerEvent::NodeEnd,
                                occurred_at_epoch_ms,
                                &mut events,
                            );
                            agenda.plan(AgendaOperation::ContinueNode {
                                node_id: next.clone(),
                                scope_id: current_scope_instance_id,
                            });
                        }
                    }
                }
                AgendaOperation::TakeOutgoingFlows { node_id, scope_id } => {
                    for target in definition.node(&node_id)?.targets_vec() {
                        agenda.plan(AgendaOperation::ContinueNode {
                            node_id: target,
                            scope_id: scope_id.clone(),
                        });
                    }
                }
                AgendaOperation::EndExecution { node_id, scope_id } => {
                    if let Some(owner_scope_id) = definition.owner_scope_id(&node_id) {
                        let scope_instance_id = scope_id
                            .ok_or_else(|| DomainError::ScopeContextMissing(node_id.clone()))?;
                        let completed_scope =
                            routing.complete_scope(&scope_instance_id, owner_scope_id)?;
                        events.push(DomainEvent::ScopeCompleted {
                            scope_instance_id: scope_instance_id.clone(),
                            scope_node_id: owner_scope_id.clone(),
                            end_node_id: node_id.clone(),
                            occurred_at_epoch_ms,
                        });
                        disarm_boundary_events(
                            owner_scope_id,
                            routing,
                            occurred_at_epoch_ms,
                            &mut events,
                        );
                        emit_node_listeners(
                            definition,
                            owner_scope_id,
                            ListenerEvent::NodeEnd,
                            occurred_at_epoch_ms,
                            &mut events,
                        );
                        match definition.node(owner_scope_id)? {
                            Node::SubProcess { .. } | Node::Transaction { .. } => {
                                agenda.plan(AgendaOperation::ContinueNode {
                                    node_id: definition.sub_process_exit(owner_scope_id)?.clone(),
                                    scope_id: completed_scope.parent_scope_instance_id,
                                });
                            }
                            Node::AdHocSubProcess { .. } => {
                                // Re-insert the ad-hoc scope unless completion condition is satisfied.
                                routing
                                    .active_scopes
                                    .insert(scope_instance_id.clone(), completed_scope);
                                let _ = maybe_complete_ad_hoc_by_condition(
                                    definition,
                                    owner_scope_id,
                                    variables,
                                    routing,
                                    agenda,
                                    max_expr_steps,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                )?;
                            }
                            Node::EventSubProcess {
                                interrupt_parent_scope,
                                ..
                            } => {
                                if *interrupt_parent_scope
                                    && let Some(parent_scope_id) =
                                        completed_scope.parent_scope_instance_id
                                    && let Some(parent_scope) =
                                        routing.active_scopes.get(&parent_scope_id).cloned()
                                {
                                    let _ = routing.complete_scope(
                                        &parent_scope_id,
                                        &parent_scope.scope_node_id,
                                    )?;
                                    events.push(DomainEvent::ScopeCompleted {
                                        scope_instance_id: parent_scope_id,
                                        scope_node_id: parent_scope.scope_node_id.clone(),
                                        end_node_id: node_id,
                                        occurred_at_epoch_ms,
                                    });
                                    disarm_boundary_events(
                                        &parent_scope.scope_node_id,
                                        routing,
                                        occurred_at_epoch_ms,
                                        &mut events,
                                    );
                                    if matches!(
                                        definition.node(&parent_scope.scope_node_id)?,
                                        Node::SubProcess { .. } | Node::Transaction { .. }
                                    ) {
                                        agenda.plan(AgendaOperation::ContinueNode {
                                            node_id: definition
                                                .sub_process_exit(&parent_scope.scope_node_id)?
                                                .clone(),
                                            scope_id: parent_scope.parent_scope_instance_id,
                                        });
                                    }
                                } else if routing.has_outstanding_work(&definition.start_node)
                                    || !agenda.is_empty()
                                {
                                    events.push(DomainEvent::WorkflowBranchCompleted {
                                        end_node_id: node_id,
                                        occurred_at_epoch_ms,
                                    });
                                } else {
                                    disarm_boundary_events(
                                        &definition.start_node,
                                        routing,
                                        occurred_at_epoch_ms,
                                        &mut events,
                                    );
                                    emit_process_listeners(
                                        definition,
                                        ListenerEvent::ProcessEnd,
                                        occurred_at_epoch_ms,
                                        &mut events,
                                    );
                                    events.push(DomainEvent::WorkflowCompleted {
                                        occurred_at_epoch_ms,
                                    });
                                }
                            }
                            _ => {
                                return Err(DomainError::InvalidScopeOwner(owner_scope_id.clone()));
                            }
                        }
                    } else if routing.has_outstanding_work(&definition.start_node)
                        || !agenda.is_empty()
                    {
                        events.push(DomainEvent::WorkflowBranchCompleted {
                            end_node_id: node_id,
                            occurred_at_epoch_ms,
                        });
                    } else {
                        disarm_boundary_events(
                            &definition.start_node,
                            routing,
                            occurred_at_epoch_ms,
                            &mut events,
                        );
                        emit_process_listeners(
                            definition,
                            ListenerEvent::ProcessEnd,
                            occurred_at_epoch_ms,
                            &mut events,
                        );
                        events.push(DomainEvent::WorkflowCompleted {
                            occurred_at_epoch_ms,
                        });
                    }
                }
                AgendaOperation::DestroyScope {
                    scope_instance_id,
                    reason,
                } => {
                    destroy_scope_recursive(
                        definition,
                        routing,
                        &scope_instance_id,
                        &reason,
                        occurred_at_epoch_ms,
                        &mut events,
                    )?;
                }
                AgendaOperation::PropagateError {
                    from_scope_id,
                    origin_node,
                    error_code,
                } => {
                    propagate_bpmn_error(
                        definition,
                        routing,
                        agenda,
                        from_scope_id.as_ref(),
                        &origin_node,
                        &error_code,
                        occurred_at_epoch_ms,
                        &mut events,
                    )?;
                }
                AgendaOperation::PropagateEscalation {
                    from_scope_id,
                    origin_node,
                    escalation_code,
                } => {
                    let _ = propagate_escalation(
                        definition,
                        routing,
                        agenda,
                        from_scope_id.as_ref(),
                        &origin_node,
                        &escalation_code,
                        occurred_at_epoch_ms,
                        &mut events,
                    )?;
                }
                AgendaOperation::EvaluateInactiveJoins => {
                    evaluate_inactive_joins(
                        definition,
                        routing,
                        agenda,
                        occurred_at_epoch_ms,
                        &mut events,
                    )?;
                }
                AgendaOperation::EvaluateVariableListeners { .. } => {
                    evaluate_variable_listeners(
                        definition,
                        variables,
                        routing,
                        agenda,
                        max_expr_steps,
                        occurred_at_epoch_ms,
                        &mut events,
                    )?;
                }
            }
        }

        // Deferred Phase 1: check unstructured Inclusive Joins once main agenda settles.
        if routing.has_unstructured_pending_joins() {
            let before = events.len();
            evaluate_inactive_joins(
                definition,
                routing,
                agenda,
                occurred_at_epoch_ms,
                &mut events,
            )?;
            if !agenda.is_empty() || events.len() != before {
                continue;
            }
        }

        // Deferred Phase 2: notify variable listeners if any variables changed.
        let changed = agenda.take_changed_variables();
        if !changed.is_empty() {
            agenda.plan(AgendaOperation::EvaluateVariableListeners {
                changed_variables: changed,
            });
            continue;
        }

        break;
    }

    Ok(events)
}

#[allow(clippy::too_many_lines)]
pub(super) fn destroy_scope_recursive(
    definition: &WorkflowDefinition,
    routing: &mut RoutingState,
    root_scope_instance_id: &ScopeInstanceId,
    reason: &str,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<(), DomainError> {
    if !routing.active_scopes.contains_key(root_scope_instance_id) {
        return Err(DomainError::ScopeInstanceNotActive(
            root_scope_instance_id.clone(),
        ));
    }
    // Collect target scope and all active descendant scopes.
    let mut to_destroy = vec![root_scope_instance_id.clone()];
    let mut idx = 0_usize;
    while idx < to_destroy.len() {
        let parent_id = to_destroy[idx].clone();
        idx += 1;
        for (candidate_id, scope) in &routing.active_scopes {
            if scope.parent_scope_instance_id.as_ref() == Some(&parent_id)
                && !to_destroy.contains(candidate_id)
            {
                to_destroy.push(candidate_id.clone());
            }
        }
    }
    // Destroy deepest scopes first.
    to_destroy.reverse();

    let destroyed_scope_nodes: BTreeSet<NodeId> = to_destroy
        .iter()
        .filter_map(|id| routing.active_scopes.get(id).map(|s| s.scope_node_id.clone()))
        .collect();

    // Identify all nodes owned by any destroyed scope.
    let owned_nodes: BTreeSet<NodeId> = definition
        .nodes
        .keys()
        .filter(|node_id| {
            definition
                .owner_scope_id(node_id)
                .is_some_and(|owner| destroyed_scope_nodes.contains(owner))
        })
        .cloned()
        .collect();

    // Cancel tokens, user tasks, multi-instances, child workflows, joins, and boundaries inside destroyed scopes.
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

    for scope_instance_id in to_destroy {
        if let Some(scope) = routing.active_scopes.remove(&scope_instance_id) {
            disarm_boundary_events(&scope.scope_node_id, routing, occurred_at_epoch_ms, events);
            events.push(DomainEvent::ScopeCancelled {
                scope_instance_id,
                scope_node_id: scope.scope_node_id,
                reason: reason.to_owned(),
                occurred_at_epoch_ms,
            });
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn propagate_bpmn_error(
    definition: &WorkflowDefinition,
    routing: &mut RoutingState,
    agenda: &mut ExecutionAgenda,
    from_scope_id: Option<&ScopeInstanceId>,
    origin_node: &NodeId,
    error_code: &str,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<(), DomainError> {
    // 1. Check armed Error boundary on the origin node itself.
    if let Some(boundary) = find_matching_error_boundary(definition, routing, origin_node, error_code)
    {
        let boundary_id = boundary.id.clone();
        let target = boundary.target.clone();
        let cancel = boundary.cancel_activity;
        events.push(DomainEvent::ErrorPropagated {
            origin_node_id: origin_node.clone(),
            error_code: error_code.to_owned(),
            handled_by_boundary_event_id: boundary_id.clone(),
            occurred_at_epoch_ms,
        });
        let tokens = routing.active_tokens.get(origin_node).copied().unwrap_or_default();
        let cancelled_tokens = u32::from(cancel && tokens > 0);
        events.push(DomainEvent::BoundaryEventTriggered {
            boundary_event_id: boundary_id,
            attached_node_id: origin_node.clone(),
            target_node_id: target.clone(),
            cancel_activity: cancel,
            cancelled_iterations: Vec::new(),
            cancelled_task_tokens: cancelled_tokens,
            occurred_at_epoch_ms,
        });
        if cancel {
            routing.cancel_activity(origin_node, cancelled_tokens)?;
        }
        agenda.plan(AgendaOperation::ContinueNode {
            node_id: target,
            scope_id: from_scope_id.cloned(),
        });
        return Ok(());
    }

    // 2. Walk up enclosing scopes for a matching Error EventSubProcess or Error boundary on a SubProcess.
    let mut cursor = from_scope_id.cloned();
    while let Some(scope_instance_id) = cursor {
        let Some(scope) = routing.active_scopes.get(&scope_instance_id).cloned() else {
            break;
        };
        if let Some((event_sub_id, subscription)) = find_matching_error_event_subprocess(
            definition,
            routing,
            Some(&scope.scope_node_id),
            error_code,
        ) {
            events.push(DomainEvent::ErrorPropagated {
                origin_node_id: origin_node.clone(),
                error_code: error_code.to_owned(),
                handled_by_boundary_event_id: event_sub_id.clone(),
                occurred_at_epoch_ms,
            });
            fire_subscription(
                definition,
                routing,
                agenda,
                &event_sub_id,
                &subscription,
                occurred_at_epoch_ms,
                events,
            )?;
            return Ok(());
        }
        if let Some(boundary) =
            find_matching_error_boundary(definition, routing, &scope.scope_node_id, error_code)
        {
            let boundary_id = boundary.id.clone();
            let target = boundary.target.clone();
            events.push(DomainEvent::ErrorPropagated {
                origin_node_id: origin_node.clone(),
                error_code: error_code.to_owned(),
                handled_by_boundary_event_id: boundary_id.clone(),
                occurred_at_epoch_ms,
            });
            events.push(DomainEvent::BoundaryEventTriggered {
                boundary_event_id: boundary_id.clone(),
                attached_node_id: scope.scope_node_id.clone(),
                target_node_id: target.clone(),
                cancel_activity: true,
                cancelled_iterations: Vec::new(),
                cancelled_task_tokens: 0,
                occurred_at_epoch_ms,
            });
            agenda.plan(AgendaOperation::DestroyScope {
                scope_instance_id,
                reason: format!("error:{error_code}"),
            });
            agenda.plan(AgendaOperation::ContinueNode {
                node_id: target,
                scope_id: scope.parent_scope_instance_id,
            });
            return Ok(());
        }
        cursor = scope.parent_scope_instance_id;
    }

    // 3. Check root-level Error EventSubProcess.
    if let Some((event_sub_id, subscription)) =
        find_matching_error_event_subprocess(definition, routing, None, error_code)
    {
        events.push(DomainEvent::ErrorPropagated {
            origin_node_id: origin_node.clone(),
            error_code: error_code.to_owned(),
            handled_by_boundary_event_id: event_sub_id.clone(),
            occurred_at_epoch_ms,
        });
        fire_subscription(
            definition,
            routing,
            agenda,
            &event_sub_id,
            &subscription,
            occurred_at_epoch_ms,
            events,
        )?;
        return Ok(());
    }

    Err(DomainError::UnhandledBpmnError {
        node: origin_node.clone(),
        error_code: error_code.to_owned(),
    })
}

fn find_matching_error_event_subprocess(
    definition: &WorkflowDefinition,
    routing: &RoutingState,
    parent_scope_node: Option<&NodeId>,
    error_code: &str,
) -> Option<(NodeId, ActiveBoundarySubscription)> {
    let mut catch_all = None;
    for (event_sub_id, _, trigger) in definition.event_subprocesses_for_scope(parent_scope_node) {
        let Some(sub) = routing.active_boundary_subscriptions.get(event_sub_id) else {
            continue;
        };
        if let BoundaryTrigger::Error { error_ref } = trigger {
            match error_ref.as_deref() {
                Some(expected) if expected == error_code => {
                    return Some((event_sub_id.clone(), sub.clone()));
                }
                None if catch_all.is_none() => {
                    catch_all = Some((event_sub_id.clone(), sub.clone()));
                }
                _ => {}
            }
        }
    }
    catch_all
}

/// Propagates a BPMN escalation up enclosing scopes to a matching Escalation `EventSubProcess`
/// or Escalation `BoundaryEvent`. Returns `Ok(true)` if an interrupting handler took over the
/// current execution scope, or `Ok(false)` if a non-interrupting handler fired (or no handler
/// matched in standard BPMN non-fatal escalation semantics).
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn propagate_escalation(
    definition: &WorkflowDefinition,
    routing: &mut RoutingState,
    agenda: &mut ExecutionAgenda,
    from_scope_id: Option<&ScopeInstanceId>,
    origin_node: &NodeId,
    escalation_code: &str,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<bool, DomainError> {
    let mut cursor = from_scope_id.cloned();
    while let Some(scope_instance_id) = cursor {
        let Some(scope) = routing.active_scopes.get(&scope_instance_id).cloned() else {
            break;
        };
        if let Some((event_sub_id, subscription)) = find_matching_escalation_event_subprocess(
            definition,
            routing,
            Some(&scope.scope_node_id),
            escalation_code,
        ) {
            let interrupting = subscription.cancel_activity;
            events.push(DomainEvent::EscalationPropagated {
                origin_node_id: origin_node.clone(),
                escalation_code: escalation_code.to_owned(),
                handled_by_node_id: event_sub_id.clone(),
                occurred_at_epoch_ms,
            });
            fire_subscription(
                definition,
                routing,
                agenda,
                &event_sub_id,
                &subscription,
                occurred_at_epoch_ms,
                events,
            )?;
            return Ok(interrupting);
        }
        if let Some(boundary) = find_matching_escalation_boundary(
            definition,
            routing,
            &scope.scope_node_id,
            escalation_code,
        ) {
            let boundary_id = boundary.id.clone();
            let target = boundary.target.clone();
            let cancel = boundary.cancel_activity;
            events.push(DomainEvent::EscalationPropagated {
                origin_node_id: origin_node.clone(),
                escalation_code: escalation_code.to_owned(),
                handled_by_node_id: boundary_id.clone(),
                occurred_at_epoch_ms,
            });
            events.push(DomainEvent::BoundaryEventTriggered {
                boundary_event_id: boundary_id,
                attached_node_id: scope.scope_node_id.clone(),
                target_node_id: target.clone(),
                cancel_activity: cancel,
                cancelled_iterations: Vec::new(),
                cancelled_task_tokens: 0,
                occurred_at_epoch_ms,
            });
            if cancel {
                agenda.plan(AgendaOperation::DestroyScope {
                    scope_instance_id,
                    reason: format!("escalation:{escalation_code}"),
                });
            }
            agenda.plan(AgendaOperation::ContinueNode {
                node_id: target,
                scope_id: scope.parent_scope_instance_id,
            });
            return Ok(cancel);
        }
        cursor = scope.parent_scope_instance_id;
    }

    if let Some((event_sub_id, subscription)) =
        find_matching_escalation_event_subprocess(definition, routing, None, escalation_code)
    {
        let interrupting = subscription.cancel_activity;
        events.push(DomainEvent::EscalationPropagated {
            origin_node_id: origin_node.clone(),
            escalation_code: escalation_code.to_owned(),
            handled_by_node_id: event_sub_id.clone(),
            occurred_at_epoch_ms,
        });
        fire_subscription(
            definition,
            routing,
            agenda,
            &event_sub_id,
            &subscription,
            occurred_at_epoch_ms,
            events,
        )?;
        return Ok(interrupting);
    }

    Err(DomainError::UnhandledBpmnEscalation {
        node: origin_node.clone(),
        escalation_code: escalation_code.to_owned(),
    })
}

fn find_matching_escalation_boundary<'a>(
    definition: &'a WorkflowDefinition,
    routing: &RoutingState,
    owner: &NodeId,
    escalation_code: &str,
) -> Option<&'a BoundaryEventDefinition> {
    let mut catch_all = None;
    for boundary in definition.boundary_events(owner) {
        if !routing.active_boundary_subscriptions.contains_key(&boundary.id) {
            continue;
        }
        if let BoundaryTrigger::Escalation { escalation_ref } = &boundary.trigger {
            match escalation_ref.as_deref() {
                Some(expected) if expected == escalation_code => return Some(boundary),
                None if catch_all.is_none() => catch_all = Some(boundary),
                _ => {}
            }
        }
    }
    catch_all
}

fn find_matching_escalation_event_subprocess(
    definition: &WorkflowDefinition,
    routing: &RoutingState,
    parent_scope_node: Option<&NodeId>,
    escalation_code: &str,
) -> Option<(NodeId, ActiveBoundarySubscription)> {
    let mut catch_all = None;
    for (event_sub_id, _, trigger) in definition.event_subprocesses_for_scope(parent_scope_node) {
        let Some(sub) = routing.active_boundary_subscriptions.get(event_sub_id) else {
            continue;
        };
        if let BoundaryTrigger::Escalation { escalation_ref } = trigger {
            match escalation_ref.as_deref() {
                Some(expected) if expected == escalation_code => {
                    return Some((event_sub_id.clone(), sub.clone()));
                }
                None if catch_all.is_none() => {
                    catch_all = Some((event_sub_id.clone(), sub.clone()));
                }
                _ => {}
            }
        }
    }
    catch_all
}

/// Delivers a thrown signal to any matching armed `BoundaryTrigger::Signal` subscriptions
/// within the same workflow instance. Returns `Ok(true)` if an interrupting `EventSubProcess`
/// terminated the current execution flow.
fn deliver_local_signal(
    definition: &WorkflowDefinition,
    routing: &mut RoutingState,
    agenda: &mut ExecutionAgenda,
    signal_ref: &str,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<bool, DomainError> {
    let matching: Vec<(NodeId, ActiveBoundarySubscription)> = routing
        .active_boundary_subscriptions
        .iter()
        .filter(|(_, sub)| matches!(&sub.trigger, BoundaryTrigger::Signal { signal_ref: r } if r == signal_ref))
        .map(|(id, sub)| (id.clone(), sub.clone()))
        .collect();
    let mut interrupted_root = false;
    for (sub_id, sub) in matching {
        if !routing.active_boundary_subscriptions.contains_key(&sub_id) {
            continue;
        }
        let is_interrupting_event_sub = sub.cancel_activity
            && sub_id == sub.target_node_id
            && matches!(definition.node(&sub_id), Ok(Node::EventSubProcess { .. }));
        fire_subscription(
            definition,
            routing,
            agenda,
            &sub_id,
            &sub,
            occurred_at_epoch_ms,
            events,
        )?;
        if is_interrupting_event_sub {
            interrupted_root = true;
            break;
        }
    }
    Ok(interrupted_root)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn evaluate_variable_listeners(
    definition: &WorkflowDefinition,
    variables: &BTreeMap<String, WorkflowValue>,
    routing: &mut RoutingState,
    agenda: &mut ExecutionAgenda,
    max_expr_steps: u32,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<(), DomainError> {
    let conditional_subs: Vec<(NodeId, ActiveBoundarySubscription)> = routing
        .active_boundary_subscriptions
        .iter()
        .filter(|(_, sub)| matches!(sub.trigger, BoundaryTrigger::Conditional { .. }))
        .map(|(id, sub)| (id.clone(), sub.clone()))
        .collect();
    for (sub_id, sub) in conditional_subs {
        if !routing.active_boundary_subscriptions.contains_key(&sub_id) {
            continue;
        }
        let BoundaryTrigger::Conditional { .. } = sub.trigger else {
            continue;
        };
        let Some(condition) = definition.conditional_expr(&sub_id) else {
            continue;
        };
        let scope_id = active_scope_in_routing(definition, routing, &sub.attached_node_id)
            .ok()
            .flatten();
        let satisfied = {
            let scoped_vars =
                ScopedVariableView::new(variables, &routing.active_scopes, scope_id.as_ref());
            matches!(eval_feel_bool(condition, &scoped_vars, max_expr_steps), Ok(true))
        };
        if satisfied {
            fire_subscription(
                definition,
                routing,
                agenda,
                &sub_id,
                &sub,
                occurred_at_epoch_ms,
                events,
            )?;
        }
    }
    Ok(())
}

fn find_matching_error_boundary<'a>(
    definition: &'a WorkflowDefinition,
    routing: &RoutingState,
    owner: &NodeId,
    error_code: &str,
) -> Option<&'a BoundaryEventDefinition> {
    let mut catch_all = None;
    for boundary in definition.boundary_events(owner) {
        if !routing.active_boundary_subscriptions.contains_key(&boundary.id) {
            continue;
        }
        if let BoundaryTrigger::Error { error_ref } = &boundary.trigger {
            match error_ref.as_deref() {
                Some(expected) if expected == error_code => return Some(boundary),
                None if catch_all.is_none() => catch_all = Some(boundary),
                _ => {}
            }
        }
    }
    catch_all
}

fn evaluate_inactive_joins(
    definition: &WorkflowDefinition,
    routing: &mut RoutingState,
    agenda: &mut ExecutionAgenda,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<(), DomainError> {
    let candidates: Vec<NodeId> = routing
        .pending_joins
        .iter()
        .filter(|(_, join)| join.expected_tokens == 0 && join.arrived_tokens > 0)
        .map(|(node_id, _)| node_id.clone())
        .collect();
    if candidates.is_empty() {
        return Ok(());
    }
    let active_nodes = routing.all_active_wait_nodes();
    for join_id in candidates {
        if has_reachable_active_work_for_join(definition, &active_nodes, &join_id) {
            continue;
        }
        let Node::InclusiveJoin { next, .. } = definition.node(&join_id)? else {
            continue;
        };
        let scope_id = definition
            .owner_scope_id(&join_id)
            .and_then(|owner_scope| {
                routing
                    .active_scopes
                    .iter()
                    .find(|(_, scope)| &scope.scope_node_id == owner_scope)
                    .map(|(id, _)| id.clone())
            });
        routing.close_join(&join_id);
        events.push(DomainEvent::GatewayJoined {
            gateway_id: join_id,
            occurred_at_epoch_ms,
        });
        agenda.plan(AgendaOperation::ContinueNode {
            node_id: next.clone(),
            scope_id,
        });
    }
    Ok(())
}

#[derive(Clone)]
pub(super) struct RoutingState {
    pub(super) active_tokens: BTreeMap<NodeId, u32>,
    pub(super) pending_joins: BTreeMap<NodeId, PendingGatewayJoin>,
    pub(super) active_multi_instances: BTreeMap<NodeId, ActiveMultiInstance>,
    pub(super) active_boundary_subscriptions: BTreeMap<NodeId, ActiveBoundarySubscription>,
    pub(super) active_scopes: BTreeMap<ScopeInstanceId, ActiveExecutionScope>,
    pub(super) scope_invocation_counts: BTreeMap<NodeId, u64>,
    pub(super) active_child_workflows: BTreeMap<NodeId, ActiveChildWorkflow>,
    pub(super) node_loop_counts: BTreeMap<NodeId, u32>,
    pub(super) active_ad_hoc_subprocesses: BTreeMap<NodeId, ActiveAdHocSubProcess>,
}

impl From<&InstanceState> for RoutingState {
    fn from(state: &InstanceState) -> Self {
        Self {
            active_tokens: state.active_tokens.clone(),
            pending_joins: state.pending_gateway_joins.clone(),
            active_multi_instances: state.active_multi_instances.clone(),
            active_boundary_subscriptions: state.active_boundary_subscriptions.clone(),
            active_scopes: state.active_scopes.clone(),
            scope_invocation_counts: state.scope_invocation_counts.clone(),
            active_child_workflows: state.active_child_workflows.clone(),
            node_loop_counts: state.node_loop_counts.clone(),
            active_ad_hoc_subprocesses: state.active_ad_hoc_subprocesses.clone(),
        }
    }
}

pub(super) struct MultiInstanceProgress {
    pub(super) completed: bool,
}

impl RoutingState {
    pub(super) fn has_outstanding_work(&self, start_node: &NodeId) -> bool {
        let has_non_root_subscriptions = self
            .active_boundary_subscriptions
            .values()
            .any(|sub| &sub.attached_node_id != start_node);
        let has_active_scopes = self
            .active_scopes
            .values()
            .any(|scope| !scope.retained_for_compensation);
        !self.active_tokens.is_empty()
            || !self.pending_joins.is_empty()
            || !self.active_multi_instances.is_empty()
            || has_non_root_subscriptions
            || has_active_scopes
            || !self.active_child_workflows.is_empty()
            || !self.active_ad_hoc_subprocesses.is_empty()
    }

    pub(super) fn record_completed_activity(
        &mut self,
        scope_id: Option<&ScopeInstanceId>,
        node_id: &NodeId,
    ) {
        let mut cursor = scope_id.cloned();
        let mut guard = 0_usize;
        while let Some(id) = cursor {
            if guard > self.active_scopes.len() {
                break;
            }
            guard += 1;
            let Some(scope) = self.active_scopes.get_mut(&id) else {
                break;
            };
            if !scope.retained_for_compensation && scope.iteration.is_none() {
                scope.completed_activities.push(node_id.clone());
            }
            cursor = scope.parent_scope_instance_id.clone();
        }
    }

    fn record_node_visit(&mut self, node_id: &NodeId) -> u32 {
        let count = self.node_loop_counts.entry(node_id.clone()).or_default();
        *count = count.saturating_add(1);
        *count
    }

    fn has_unstructured_pending_joins(&self) -> bool {
        self.pending_joins
            .values()
            .any(|join| join.expected_tokens == 0 && join.arrived_tokens > 0)
    }

    fn all_active_wait_nodes(&self) -> BTreeSet<NodeId> {
        let mut nodes = BTreeSet::new();
        nodes.extend(self.active_tokens.keys().cloned());
        nodes.extend(self.active_multi_instances.keys().cloned());
        nodes.extend(self.active_child_workflows.keys().cloned());
        for sub in self.active_boundary_subscriptions.values() {
            nodes.insert(sub.attached_node_id.clone());
        }
        nodes
    }

    pub(super) fn enter_scope(
        &mut self,
        scope_node_id: &NodeId,
        start_node_id: &NodeId,
        parent_scope_instance_id: Option<ScopeInstanceId>,
    ) -> Result<(ScopeInstanceId, u64), DomainError> {
        if self
            .active_scopes
            .values()
            .any(|scope| &scope.scope_node_id == scope_node_id)
        {
            return Err(DomainError::ScopeAlreadyActive(scope_node_id.clone()));
        }
        let invocation = self
            .scope_invocation_counts
            .get(scope_node_id)
            .copied()
            .unwrap_or_default()
            .checked_add(1)
            .ok_or_else(|| DomainError::ScopeInvocationOverflow(scope_node_id.clone()))?;
        let identity = parent_scope_instance_id.as_ref().map_or_else(
            || format!("{scope_node_id}#{invocation}"),
            |parent| format!("{parent}/{scope_node_id}#{invocation}"),
        );
        let scope_instance_id = ScopeInstanceId::new(identity)
            .map_err(|_| DomainError::InvalidScopeInstanceIdentity(scope_node_id.clone()))?;
        self.scope_invocation_counts
            .insert(scope_node_id.clone(), invocation);
        self.active_scopes.insert(
            scope_instance_id.clone(),
            ActiveExecutionScope {
                scope_node_id: scope_node_id.clone(),
                start_node_id: start_node_id.clone(),
                parent_scope_instance_id,
                invocation,
                local_variables: BTreeMap::new(),
                iteration: None,
                retained_for_compensation: false,
                completed_activities: Vec::new(),
            },
        );
        Ok((scope_instance_id, invocation))
    }

    pub(super) fn complete_scope(
        &mut self,
        scope_instance_id: &ScopeInstanceId,
        expected_scope_node_id: &NodeId,
    ) -> Result<ActiveExecutionScope, DomainError> {
        let scope = self
            .active_scopes
            .remove(scope_instance_id)
            .ok_or_else(|| DomainError::ScopeInstanceNotActive(scope_instance_id.clone()))?;
        if &scope.scope_node_id != expected_scope_node_id {
            return Err(DomainError::ScopeInstanceOwnerMismatch {
                scope_instance_id: scope_instance_id.clone(),
                expected: expected_scope_node_id.clone(),
                actual: scope.scope_node_id,
            });
        }
        Ok(scope)
    }

    pub(super) fn activate_task(&mut self, node_id: &NodeId) -> Result<(), DomainError> {
        let count = self.active_tokens.entry(node_id.clone()).or_default();
        *count = count
            .checked_add(1)
            .ok_or_else(|| DomainError::TokenCountOverflow(node_id.clone()))?;
        Ok(())
    }

    pub(super) fn complete_task(&mut self, node_id: &NodeId) -> Result<(), DomainError> {
        let Some(count) = self.active_tokens.get_mut(node_id) else {
            return Err(DomainError::TaskNotActive(node_id.clone()));
        };
        *count -= 1;
        if *count == 0 {
            self.active_tokens.remove(node_id);
        }
        Ok(())
    }

    pub(super) fn start_multi_instance(
        &mut self,
        node_id: &NodeId,
        state: ActiveMultiInstance,
    ) -> Result<(), DomainError> {
        if self
            .active_multi_instances
            .insert(node_id.clone(), state)
            .is_some()
        {
            return Err(DomainError::MultiInstanceAlreadyActive(node_id.clone()));
        }
        Ok(())
    }

    pub(super) fn activate_next_multi_instance(
        &mut self,
        node_id: &NodeId,
    ) -> Result<(u32, TaskType, Option<WorkflowValue>), DomainError> {
        let (iteration, task_type, item, item_variable) = {
            let active = self
                .active_multi_instances
                .get_mut(node_id)
                .ok_or_else(|| DomainError::MultiInstanceNotActive(node_id.clone()))?;
            if active.next_iteration >= active.total_instances
                || active.active_iterations.len() >= active.max_parallelism as usize
            {
                return Err(DomainError::MultiInstanceActivationLimit(node_id.clone()));
            }
            let iteration = active.next_iteration;
            active.next_iteration = active
                .next_iteration
                .checked_add(1)
                .ok_or_else(|| DomainError::TokenCountOverflow(node_id.clone()))?;
            active.active_iterations.insert(iteration);
            let item = active.items.get(iteration as usize).cloned();
            (
                iteration,
                active.task_type.clone(),
                item,
                active.item_variable.clone(),
            )
        };
        if let Ok(scope_id) = ScopeInstanceId::new(format!("{node_id}#mi-{iteration}")) {
            let mut local_variables = BTreeMap::new();
            local_variables.insert(
                "loopCounter".to_owned(),
                WorkflowValue::Integer(i64::from(iteration)),
            );
            if let (Some(var_name), Some(val)) = (item_variable, item.as_ref()) {
                local_variables.insert(var_name, val.clone());
            }
            if let Some(active) = self.active_multi_instances.get_mut(node_id) {
                active.iteration_scopes.insert(iteration, scope_id.clone());
            }
            self.active_scopes.insert(
                scope_id,
                ActiveExecutionScope {
                    scope_node_id: node_id.clone(),
                    start_node_id: node_id.clone(),
                    parent_scope_instance_id: None,
                    invocation: u64::from(iteration).saturating_add(1),
                    local_variables,
                    iteration: Some(iteration),
                    retained_for_compensation: false,
                    completed_activities: Vec::new(),
                },
            );
        }
        Ok((iteration, task_type, item))
    }

    pub(super) fn complete_multi_instance_iteration(
        &mut self,
        node_id: &NodeId,
        iteration: u32,
        outputs: &BTreeMap<String, WorkflowValue>,
    ) -> Result<MultiInstanceProgress, DomainError> {
        let (completed, iter_scope_id) = {
            let active = self
                .active_multi_instances
                .get_mut(node_id)
                .ok_or_else(|| DomainError::MultiInstanceNotActive(node_id.clone()))?;
            if !active.active_iterations.remove(&iteration) {
                return Err(DomainError::MultiInstanceIterationNotActive {
                    node: node_id.clone(),
                    iteration,
                });
            }
            active.completed_iterations.insert(iteration);
            if !outputs.is_empty() {
                active.iteration_outputs.insert(iteration, outputs.clone());
            }
            let completed = active.completed_iterations.len() == active.total_instances as usize;
            (completed, active.iteration_scopes.get(&iteration).cloned())
        };
        if let Some(scope_id) = iter_scope_id
            && let Some(scope) = self.active_scopes.get_mut(&scope_id)
        {
            scope.local_variables.extend(outputs.clone());
            scope.retained_for_compensation = true;
        }
        Ok(MultiInstanceProgress { completed })
    }

    pub(super) fn finish_multi_instance(&mut self, node_id: &NodeId) {
        if let Some(finished) = self.active_multi_instances.remove(node_id) {
            for (iter, scope_id) in finished.iteration_scopes {
                if !finished.completed_iterations.contains(&iter) {
                    self.active_scopes.remove(&scope_id);
                } else if let Some(scope) = self.active_scopes.get_mut(&scope_id) {
                    scope.retained_for_compensation = true;
                }
            }
        }
    }

    pub(super) fn cancel_activity(
        &mut self,
        node_id: &NodeId,
        cancelled_task_tokens: u32,
    ) -> Result<(), DomainError> {
        if let Some(cancelled_mi) = self.active_multi_instances.remove(node_id) {
            for scope_id in cancelled_mi.iteration_scopes.values() {
                self.active_scopes.remove(scope_id);
            }
        }
        self.active_ad_hoc_subprocesses.remove(node_id);
        self.disarm_boundaries(node_id);
        for _ in 0..cancelled_task_tokens {
            self.complete_task(node_id)?;
        }
        Ok(())
    }

    pub(super) fn arm_boundary(
        &mut self,
        boundary_event_id: NodeId,
        subscription: ActiveBoundarySubscription,
    ) -> Result<(), DomainError> {
        if self
            .active_boundary_subscriptions
            .insert(boundary_event_id.clone(), subscription)
            .is_some()
        {
            return Err(DomainError::BoundaryEventAlreadyArmed(boundary_event_id));
        }
        Ok(())
    }

    pub(super) fn disarm_boundaries(&mut self, node_id: &NodeId) -> Vec<NodeId> {
        let boundary_event_ids = self
            .active_boundary_subscriptions
            .iter()
            .filter(|(_, subscription)| &subscription.attached_node_id == node_id)
            .map(|(boundary_event_id, _)| boundary_event_id.clone())
            .collect::<Vec<_>>();
        for boundary_event_id in &boundary_event_ids {
            self.active_boundary_subscriptions.remove(boundary_event_id);
        }
        boundary_event_ids
    }

    fn open_join(&mut self, join: &NodeId, target_count: usize) -> Result<(), DomainError> {
        let expected_tokens = u32::try_from(target_count)
            .map_err(|_| DomainError::TokenCountOverflow(join.clone()))?;
        if self
            .pending_joins
            .insert(
                join.clone(),
                PendingGatewayJoin {
                    expected_tokens,
                    arrived_tokens: 0,
                },
            )
            .is_some()
        {
            return Err(DomainError::JoinAlreadyPending(join.clone()));
        }
        Ok(())
    }

    fn arrive(&mut self, join: &NodeId) -> Result<bool, DomainError> {
        let state = self
            .pending_joins
            .get_mut(join)
            .ok_or_else(|| DomainError::UnexpectedGatewayJoin(join.clone()))?;
        state.arrived_tokens = state
            .arrived_tokens
            .checked_add(1)
            .ok_or_else(|| DomainError::TokenCountOverflow(join.clone()))?;
        if state.arrived_tokens > state.expected_tokens {
            return Err(DomainError::UnexpectedGatewayJoin(join.clone()));
        }
        Ok(state.arrived_tokens == state.expected_tokens)
    }

    fn arrive_unstructured(&mut self, join: &NodeId) -> Result<(), DomainError> {
        let entry = self
            .pending_joins
            .entry(join.clone())
            .or_insert(PendingGatewayJoin {
                expected_tokens: 0,
                arrived_tokens: 0,
            });
        entry.arrived_tokens = entry
            .arrived_tokens
            .checked_add(1)
            .ok_or_else(|| DomainError::TokenCountOverflow(join.clone()))?;
        Ok(())
    }

    fn close_join(&mut self, join: &NodeId) {
        self.pending_joins.remove(join);
    }
}

#[allow(clippy::too_many_arguments)]
fn cancel_enclosing_transaction(
    definition: &WorkflowDefinition,
    routing: &mut RoutingState,
    agenda: &mut ExecutionAgenda,
    from_scope_id: Option<&ScopeInstanceId>,
    origin_node: &NodeId,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<(), DomainError> {
    let mut cursor = from_scope_id.cloned();
    let mut tx_scope: Option<(ScopeInstanceId, ActiveExecutionScope)> = None;
    let mut guard = 0_usize;
    while let Some(scope_id) = cursor {
        if guard > routing.active_scopes.len() {
            break;
        }
        guard += 1;
        let Some(scope) = routing.active_scopes.get(&scope_id).cloned() else {
            break;
        };
        if matches!(definition.node(&scope.scope_node_id)?, Node::Transaction { .. }) {
            tx_scope = Some((scope_id, scope));
            break;
        }
        cursor = scope.parent_scope_instance_id;
    }
    let Some((tx_scope_id, scope)) = tx_scope else {
        return Err(DomainError::CancelEventOutsideTransaction {
            origin: origin_node.clone(),
        });
    };
    let tx_node_id = scope.scope_node_id.clone();
    let cancel_boundary = definition
        .boundary_events(&tx_node_id)
        .iter()
        .find(|boundary| matches!(boundary.trigger, BoundaryTrigger::Cancel))
        .cloned()
        .ok_or_else(|| DomainError::UnhandledTransactionCancel {
            transaction: tx_node_id.clone(),
        })?;

    // Trigger compensation in reverse completion order for completed activities inside the transaction.
    let mut compensated_activity_ids = Vec::new();
    for activity_id in scope.completed_activities.iter().rev() {
        let has_handler = definition
            .node_execution_metadata(activity_id)
            .and_then(|meta| meta.compensation_handler_id.as_ref())
            .is_some();
        if has_handler {
            compensated_activity_ids.push(activity_id.clone());
            events.push(DomainEvent::CompensationTriggered {
                origin_node_id: origin_node.clone(),
                activity_id: Some(activity_id.clone()),
                occurred_at_epoch_ms,
            });
        }
    }

    // Cancel all active work inside the transaction scope, then remove the transaction scope.
    cancel_scope_children(
        definition,
        routing,
        &tx_scope_id,
        &format!("transaction-cancel:{origin_node}"),
        occurred_at_epoch_ms,
        events,
    )?;
    routing.active_scopes.remove(&tx_scope_id);
    disarm_boundary_events(&tx_node_id, routing, occurred_at_epoch_ms, events);
    events.push(DomainEvent::TransactionCancelled {
        transaction_node_id: tx_node_id,
        scope_instance_id: tx_scope_id,
        compensated_activity_ids,
        handled_by_boundary_event_id: cancel_boundary.id,
        occurred_at_epoch_ms,
    });
    agenda.plan(AgendaOperation::ContinueNode {
        node_id: cancel_boundary.target,
        scope_id: scope.parent_scope_instance_id,
    });
    Ok(())
}

pub(super) fn state_variables_with_context(
    state: &InstanceState,
    context_variables: &BTreeMap<String, WorkflowValue>,
) -> BTreeMap<String, WorkflowValue> {
    let mut variables = state.variables.clone();
    variables.extend(context_variables.clone());
    variables
}

fn select_transition<'a, V: VariableLookup>(
    gateway_id: &NodeId,
    transitions: &'a [GuardedTransition],
    variables: &V,
    max_expr_steps: u32,
) -> Result<&'a NodeId, DomainError> {
    let mut selected = None;
    for transition in transitions {
        if transition.is_default() {
            continue;
        }
        if transition.evaluate(variables, max_expr_steps)? {
            if selected.is_some() {
                return Err(DomainError::AmbiguousGateway(gateway_id.clone()));
            }
            selected = Some(&transition.target);
        }
    }
    selected
        .or_else(|| {
            transitions
                .iter()
                .find(|transition| transition.is_default())
                .map(|transition| &transition.target)
        })
        .ok_or_else(|| DomainError::NoGatewayBranch(gateway_id.clone()))
}

fn select_transitions<V: VariableLookup>(
    gateway_id: &NodeId,
    transitions: &[GuardedTransition],
    variables: &V,
    max_expr_steps: u32,
) -> Result<Vec<NodeId>, DomainError> {
    let mut selected = Vec::new();
    for transition in transitions {
        if !transition.is_default() && transition.evaluate(variables, max_expr_steps)? {
            selected.push(transition.target.clone());
        }
    }
    if selected.is_empty()
        && let Some(default) = transitions
            .iter()
            .find(|transition| transition.is_default())
    {
        selected.push(default.target.clone());
    }
    if selected.is_empty() {
        Err(DomainError::NoGatewayBranch(gateway_id.clone()))
    } else {
        Ok(selected)
    }
}

#[allow(clippy::too_many_lines)]
fn evaluate_decision_table<V: VariableLookup + ?Sized>(
    table: &DecisionTable,
    variables: &V,
) -> Result<BTreeMap<String, WorkflowValue>, DomainError> {
    if let HitPolicy::Collect(operator) = table.hit_policy {
        let mut matched = Vec::new();
        for rule in &table.rules {
            if decision_rule_matches(table, rule, variables)? {
                matched.push(rule);
            }
        }
        return match operator {
            CollectOperator::List => Ok(table
                .outputs
                .iter()
                .enumerate()
                .map(|(index, output)| {
                    let list = matched
                        .iter()
                        .map(|rule| rule.output_values[index].clone())
                        .collect();
                    (output.name.clone(), WorkflowValue::List(list))
                })
                .collect()),
            CollectOperator::Count => {
                let count = i64::try_from(matched.len()).map_err(|_| {
                    DomainError::InvalidDecisionTable {
                        table_id: table.id.clone(),
                        detail: "matched rule count overflowed i64".into(),
                    }
                })?;
                Ok(table
                    .outputs
                    .iter()
                    .map(|output| (output.name.clone(), WorkflowValue::Integer(count)))
                    .collect())
            }
            CollectOperator::Sum => {
                if matched.is_empty() {
                    return Err(DomainError::NoDecisionRuleMatched(table.id.clone()));
                }
                let mut sum = 0_i64;
                for rule in matched {
                    let WorkflowValue::Integer(value) = rule.output_values[0] else {
                        return Err(DomainError::InvalidDecisionTable {
                            table_id: table.id.clone(),
                            detail: "COLLECT SUM requires integer output".into(),
                        });
                    };
                    sum = sum.checked_add(value).ok_or_else(|| {
                        DomainError::InvalidDecisionTable {
                            table_id: table.id.clone(),
                            detail: "COLLECT SUM overflowed i64".into(),
                        }
                    })?;
                }
                Ok(BTreeMap::from([(
                    table.outputs[0].name.clone(),
                    WorkflowValue::Integer(sum),
                )]))
            }
            CollectOperator::Min | CollectOperator::Max => {
                if matched.is_empty() {
                    return Err(DomainError::NoDecisionRuleMatched(table.id.clone()));
                }
                let mut extreme: Option<i64> = None;
                for rule in matched {
                    let WorkflowValue::Integer(value) = rule.output_values[0] else {
                        return Err(DomainError::InvalidDecisionTable {
                            table_id: table.id.clone(),
                            detail: "COLLECT MIN/MAX requires integer output".into(),
                        });
                    };
                    extreme = Some(match (extreme, operator) {
                        (None, _) => value,
                        (Some(current), CollectOperator::Min) => current.min(value),
                        (Some(current), CollectOperator::Max) => current.max(value),
                        _ => unreachable!(),
                    });
                }
                Ok(BTreeMap::from([(
                    table.outputs[0].name.clone(),
                    WorkflowValue::Integer(extreme.expect("matched is non-empty")),
                )]))
            }
        };
    }

    let mut selected: Option<&DecisionRule> = None;
    for rule in &table.rules {
        if decision_rule_matches(table, rule, variables)? {
            match table.hit_policy {
                HitPolicy::First | HitPolicy::Priority | HitPolicy::RuleOrder | HitPolicy::OutputOrder => {
                    selected = Some(rule);
                    break;
                }
                HitPolicy::Any => {
                    if let Some(prev) = selected {
                        if prev.output_values != rule.output_values {
                            return Err(DomainError::AmbiguousDecisionTable(table.id.clone()));
                        }
                    } else {
                        selected = Some(rule);
                    }
                }
                HitPolicy::Unique if selected.is_none() => selected = Some(rule),
                HitPolicy::Unique => {
                    return Err(DomainError::AmbiguousDecisionTable(table.id.clone()));
                }
                HitPolicy::Collect(_) => unreachable!("handled above"),
            }
        }
    }
    let rule = selected.ok_or_else(|| DomainError::NoDecisionRuleMatched(table.id.clone()))?;
    Ok(table
        .outputs
        .iter()
        .zip(&rule.output_values)
        .map(|(output, value)| (output.name.clone(), value.clone()))
        .collect())
}

fn decision_rule_matches<V: VariableLookup + ?Sized>(
    table: &DecisionTable,
    rule: &DecisionRule,
    variables: &V,
) -> Result<bool, DomainError> {
    for (input, test) in table.inputs.iter().zip(&rule.input_tests) {
        let value = variables
            .get_variable(&input.name)
            .ok_or_else(|| DomainError::DecisionInputMissing {
                table_id: table.id.clone(),
                input: input.name.clone(),
            })?;
        if !input.value_type.matches(value) {
            return Err(DomainError::DecisionInputTypeMismatch {
                table_id: table.id.clone(),
                input: input.name.clone(),
                actual: value.type_name(),
                expected: input.value_type.type_name(),
            });
        }
        if !test.matches(value) {
            return Ok(false);
        }
    }
    Ok(true)
}

impl UnaryTest {
    fn matches(&self, value: &WorkflowValue) -> bool {
        match self {
            Self::Any => true,
            Self::Equal(expected) => value == expected,
            Self::IntegerInterval(interval) => {
                let WorkflowValue::Integer(value) = value else {
                    return false;
                };
                interval.lower.is_none_or(|lower| *value >= lower)
                    && interval.upper.is_none_or(|upper| *value <= upper)
            }
        }
    }
}

impl GuardExpression {
    fn evaluate<V: VariableLookup + ?Sized>(&self, variables: &V) -> Result<bool, DomainError> {
        let actual = variables
            .get_variable(&self.variable)
            .ok_or_else(|| DomainError::GuardVariableMissing(self.variable.clone()))?;
        let ordering =
            actual
                .same_type_cmp(&self.literal)
                .ok_or_else(|| DomainError::GuardTypeMismatch {
                    variable: self.variable.clone(),
                    actual: actual.type_name(),
                    expected: self.literal.type_name(),
                })?;
        Ok(match self.operator {
            ComparisonOperator::Equal => ordering.is_eq(),
            ComparisonOperator::NotEqual => !ordering.is_eq(),
            ComparisonOperator::LessThan => ordering.is_lt(),
            ComparisonOperator::LessThanOrEqual => ordering.is_le(),
            ComparisonOperator::GreaterThan => ordering.is_gt(),
            ComparisonOperator::GreaterThanOrEqual => ordering.is_ge(),
        })
    }
}

impl GuardedTransition {
    pub(super) fn is_default(&self) -> bool {
        self.guard.is_none() && self.expression.is_none() && self.feel_expression.is_none()
    }

    fn evaluate<V: VariableLookup>(
        &self,
        variables: &V,
        max_expr_steps: u32,
    ) -> Result<bool, DomainError> {
        let count = usize::from(self.guard.is_some())
            + usize::from(self.expression.is_some())
            + usize::from(self.feel_expression.is_some());
        if count > 1 {
            return Err(DomainError::ConflictingGuardRepresentations);
        }
        if let Some(guard) = &self.guard {
            guard.evaluate(variables)
        } else if let Some(expression) = &self.expression {
            expression.evaluate(variables)
        } else if let Some(feel) = &self.feel_expression {
            eval_feel_bool(feel, variables, max_expr_steps)
        } else {
            Ok(true)
        }
    }
}

impl BooleanExpression {
    /// Evaluates a typed expression against explicitly supplied values.
    ///
    /// # Errors
    ///
    /// Returns a [`DomainError`] when a required value is missing or has a
    /// different type from the compiled expression.
    pub fn evaluate<V: VariableLookup + ?Sized>(&self, variables: &V) -> Result<bool, DomainError> {
        match self {
            Self::Comparison(guard) => guard.evaluate(variables),
            Self::Conjunction(operands) => {
                for operand in operands {
                    if !operand.evaluate(variables)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Self::Disjunction(operands) => {
                for operand in operands {
                    if operand.evaluate(variables)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            Self::Negation(operand) => Ok(!operand.evaluate(variables)?),
            Self::Constant(value) => Ok(*value),
        }
    }
}

