use std::collections::BTreeMap;

use bpmp_contracts::engine::v1 as wire;
use bpmp_domain_core::{
    ActiveAdHocSubProcess, ActiveBoundarySubscription, ActiveCase, ActiveChildWorkflow,
    ActiveExecutionScope, ActiveMultiInstance, BoundaryTimerKind, BoundaryTrigger, CaseId,
    CaseLifecycle, CaseModelId, CasePlanItemKind, CasePlanItemState, CasePlanItemStatus,
    ConfigVersion, IdentifierError, InstanceId, InstanceState, KeyScope, Lifecycle,
    MultiInstanceMode, NodeId, PendingGatewayJoin, PlanItemId, PolicyVersion, ScopeInstanceId,
    SentryId, TaskType, TenantId, WorkflowType, WorkflowValue, WorkflowVersion,
};
use prost::Message;
use thiserror::Error;

use crate::SnapshotEnvelope;

pub const SNAPSHOT_SCHEMA_VERSION: u32 = 4;

pub struct SnapshotCodec;

impl SnapshotCodec {
    pub fn encode(snapshot: &SnapshotEnvelope) -> Vec<u8> {
        to_wire(snapshot).encode_to_vec()
    }

    /// Decodes a durable snapshot into validated domain types.
    ///
    /// # Errors
    ///
    /// Returns [`SnapshotCodecError`] for malformed bytes, unsupported schemas,
    /// invalid identifiers, or inconsistent lifecycle fields.
    pub fn decode(bytes: &[u8]) -> Result<SnapshotEnvelope, SnapshotCodecError> {
        let snapshot = wire::WorkflowSnapshot::decode(bytes)
            .map_err(|error| SnapshotCodecError::Decode(error.to_string()))?;
        from_wire(upcast(snapshot)?)
    }
}

fn upcast(
    mut snapshot: wire::WorkflowSnapshot,
) -> Result<wire::WorkflowSnapshot, SnapshotCodecError> {
    match snapshot.schema_version {
        SNAPSHOT_SCHEMA_VERSION => Ok(snapshot),
        // Older snapshots predate immutable branch metadata and Phase 1 execution state.
        // Missing optional/repeated fields default cleanly to None/empty.
        0..=3 => {
            snapshot.schema_version = SNAPSHOT_SCHEMA_VERSION;
            Ok(snapshot)
        }
        version => Err(SnapshotCodecError::UnsupportedSchema(version)),
    }
}

#[allow(clippy::too_many_lines)]
fn to_wire(snapshot: &SnapshotEnvelope) -> wire::WorkflowSnapshot {
    let (lifecycle, active_node_id, suspended_active_node_id) = match &snapshot.state.lifecycle {
        Lifecycle::Initial => (wire::WorkflowLifecycle::Initial, String::new(), String::new()),
        Lifecycle::Active { active_node } => (
            wire::WorkflowLifecycle::Active,
            active_node.to_string(),
            String::new(),
        ),
        Lifecycle::Suspended { active_node } => (
            wire::WorkflowLifecycle::Suspended,
            String::new(),
            active_node.to_string(),
        ),
        Lifecycle::Completed => (
            wire::WorkflowLifecycle::Completed,
            String::new(),
            String::new(),
        ),
        Lifecycle::Cancelled => (
            wire::WorkflowLifecycle::Cancelled,
            String::new(),
            String::new(),
        ),
        Lifecycle::TerminatedForCompliance => (
            wire::WorkflowLifecycle::TerminatedForCompliance,
            String::new(),
            String::new(),
        ),
    };
    wire::WorkflowSnapshot {
        tenant_id: snapshot.tenant_id.to_string(),
        instance_id: snapshot.instance_id.to_string(),
        sequence: snapshot.state.sequence,
        schema_version: SNAPSHOT_SCHEMA_VERSION,
        workflow_type: snapshot.workflow_type.to_string(),
        workflow_version: snapshot.workflow_version.to_string(),
        lifecycle: lifecycle.into(),
        active_node_id,
        resource_branch_id: snapshot
            .state
            .resource_branch_id
            .clone()
            .unwrap_or_default(),
        resource_branch_ancestry: snapshot.state.resource_branch_ancestry.clone(),
        organization_version: snapshot.state.organization_version,
        config_version: snapshot.config_version.to_string(),
        policy_version: snapshot.policy_version.to_string(),
        encryption_key_scope: snapshot.encryption_key_scope.to_string(),
        variables: snapshot
            .state
            .variables
            .iter()
            .map(|(name, value)| wire::WorkflowVariable {
                name: name.clone(),
                value: Some(workflow_value_to_wire(value)),
            })
            .collect(),
        active_tokens: snapshot
            .state
            .active_tokens
            .iter()
            .map(|(node_id, count)| wire::ActiveToken {
                node_id: node_id.to_string(),
                count: *count,
            })
            .collect(),
        pending_gateway_joins: snapshot
            .state
            .pending_gateway_joins
            .iter()
            .map(|(gateway_id, join)| wire::PendingGatewayJoin {
                gateway_id: gateway_id.to_string(),
                expected_tokens: join.expected_tokens,
                arrived_tokens: join.arrived_tokens,
            })
            .collect(),
        active_multi_instances: snapshot
            .state
            .active_multi_instances
            .iter()
            .map(|(node_id, active)| wire::ActiveMultiInstance {
                node_id: node_id.to_string(),
                task_type: active.task_type.to_string(),
                mode: multi_instance_mode_to_wire(active.mode).into(),
                total_instances: active.total_instances,
                next_iteration: active.next_iteration,
                max_parallelism: active.max_parallelism,
                item_variable: active.item_variable.clone().unwrap_or_default(),
                items: active
                    .items
                    .iter()
                    .map(workflow_value_item_to_wire)
                    .collect(),
                active_iterations: active.active_iterations.iter().copied().collect(),
                completed_iterations: active.completed_iterations.iter().copied().collect(),
                iteration_outputs: active
                    .iteration_outputs
                    .iter()
                    .map(|(iteration, outputs)| wire::MultiInstanceIterationOutput {
                        iteration: *iteration,
                        outputs: workflow_variables_to_wire(outputs),
                    })
                    .collect(),
                iteration_scopes: active
                    .iteration_scopes
                    .iter()
                    .map(|(iteration, scope_id)| wire::MultiInstanceIterationScope {
                        iteration: *iteration,
                        scope_instance_id: scope_id.to_string(),
                    })
                    .collect(),
            })
            .collect(),
        active_boundary_subscriptions: snapshot
            .state
            .active_boundary_subscriptions
            .iter()
            .map(|(boundary_event_id, subscription)| {
                let (trigger_kind, trigger_reference) =
                    boundary_trigger_to_wire(&subscription.trigger);
                wire::ActiveBoundarySubscription {
                    boundary_event_id: boundary_event_id.to_string(),
                    attached_node_id: subscription.attached_node_id.to_string(),
                    target_node_id: subscription.target_node_id.to_string(),
                    cancel_activity: subscription.cancel_activity,
                    trigger_kind: trigger_kind.into(),
                    trigger_reference,
                    armed_at_epoch_ms: subscription.armed_at_epoch_ms,
                }
            })
            .collect(),
        active_scopes: snapshot
            .state
            .active_scopes
            .iter()
            .map(active_execution_scope_to_wire)
            .collect(),
        scope_invocation_counters: snapshot
            .state
            .scope_invocation_counts
            .iter()
            .map(scope_invocation_counter_to_wire)
            .collect(),
        active_cases: snapshot
            .state
            .active_cases
            .iter()
            .map(active_case_to_wire)
            .collect(),
        parent_instance_id: snapshot
            .state
            .parent_instance_id
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default(),
        parent_node_id: snapshot
            .state
            .parent_node_id
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default(),
        root_instance_id: snapshot
            .state
            .root_instance_id
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default(),
        active_child_workflows: snapshot
            .state
            .active_child_workflows
            .iter()
            .map(|(node_id, child)| wire::ActiveChildWorkflow {
                node_id: node_id.to_string(),
                child_instance_id: child.child_instance_id.to_string(),
                called_workflow: child.called_workflow.to_string(),
                called_version: child
                    .called_version
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_default(),
            })
            .collect(),
        suspended_active_node_id,
        node_loop_counters: snapshot
            .state
            .node_loop_counts
            .iter()
            .map(|(node_id, iterations)| wire::NodeLoopCounter {
                node_id: node_id.to_string(),
                iterations: *iterations,
            })
            .collect(),
        active_ad_hoc_sub_processes: snapshot
            .state
            .active_ad_hoc_subprocesses
            .iter()
            .map(|(node_id, ad_hoc)| wire::ActiveAdHocSubProcess {
                node_id: node_id.to_string(),
                scope_instance_id: ad_hoc.scope_instance_id.to_string(),
                active_activity_ids: ad_hoc
                    .active_activities
                    .iter()
                    .map(ToString::to_string)
                    .collect(),
                completed_activity_ids: ad_hoc
                    .completed_activities
                    .iter()
                    .map(ToString::to_string)
                    .collect(),
            })
            .collect(),
        project_id: snapshot
            .state
            .project_id
            .as_ref()
            .map_or_else(String::new, ToString::to_string),
        completed_compensable_nodes: Vec::new(),
    }
}

fn active_case_to_wire((case_id, active): (&CaseId, &ActiveCase)) -> wire::ActiveCase {
    wire::ActiveCase {
        case_id: case_id.to_string(),
        status: case_lifecycle_name(active.lifecycle).into(),
        satisfied_sentry_ids: active
            .satisfied_sentries
            .iter()
            .map(ToString::to_string)
            .collect(),
        plan_items: active
            .plan_items
            .iter()
            .map(|(plan_item_id, state)| wire::CasePlanItemState {
                plan_item_id: plan_item_id.to_string(),
                kind: case_plan_item_kind_name(state.kind).into(),
                status: case_plan_item_status_name(state.status).into(),
            })
            .collect(),
        case_model_id: active.model_id.to_string(),
    }
}

fn active_execution_scope_to_wire(
    (scope_instance_id, scope): (&ScopeInstanceId, &ActiveExecutionScope),
) -> wire::ActiveExecutionScope {
    wire::ActiveExecutionScope {
        scope_instance_id: scope_instance_id.to_string(),
        scope_node_id: scope.scope_node_id.to_string(),
        start_node_id: scope.start_node_id.to_string(),
        parent_scope_instance_id: scope
            .parent_scope_instance_id
            .as_ref()
            .map(ToString::to_string),
        invocation: scope.invocation,
        local_variables: workflow_variables_to_wire(&scope.local_variables),
        iteration: scope.iteration,
        retained_for_compensation: scope.retained_for_compensation,
        completed_activities: scope
            .completed_activities
            .iter()
            .map(ToString::to_string)
            .collect(),
    }
}

fn scope_invocation_counter_to_wire(
    (scope_node_id, invocations): (&NodeId, &u64),
) -> wire::ScopeInvocationCounter {
    wire::ScopeInvocationCounter {
        scope_node_id: scope_node_id.to_string(),
        invocations: *invocations,
    }
}

fn valid_resource_branch_scope(
    branch_id: Option<&str>,
    ancestry: &[String],
    organization_version: u64,
) -> bool {
    if ancestry.is_empty() {
        return organization_version == 0;
    }
    organization_version > 0
        && branch_id.is_some_and(|branch| ancestry.last().is_some_and(|leaf| leaf == branch))
        && ancestry.iter().all(|branch| !branch.trim().is_empty())
}

#[allow(clippy::too_many_lines)]
fn from_wire(snapshot: wire::WorkflowSnapshot) -> Result<SnapshotEnvelope, SnapshotCodecError> {
    if snapshot.schema_version != SNAPSHOT_SCHEMA_VERSION {
        return Err(SnapshotCodecError::UnsupportedSchema(
            snapshot.schema_version,
        ));
    }
    let lifecycle = lifecycle_from_wire(
        snapshot.lifecycle,
        snapshot.active_node_id,
        snapshot.suspended_active_node_id,
    )?;
    let active_tokens = snapshot
        .active_tokens
        .into_iter()
        .map(|token| {
            if token.count == 0 {
                return Err(SnapshotCodecError::InvalidTokenState);
            }
            Ok((
                identifier(NodeId::new, token.node_id, "active_token.node_id")?,
                token.count,
            ))
        })
        .collect::<Result<_, _>>()?;
    let pending_gateway_joins = snapshot
        .pending_gateway_joins
        .into_iter()
        .map(|join| {
            let valid_structured =
                join.expected_tokens > 0 && join.arrived_tokens < join.expected_tokens;
            let valid_unstructured = join.expected_tokens == 0 && join.arrived_tokens > 0;
            if !valid_structured && !valid_unstructured {
                return Err(SnapshotCodecError::InvalidTokenState);
            }
            Ok((
                identifier(NodeId::new, join.gateway_id, "pending_join.gateway_id")?,
                PendingGatewayJoin {
                    expected_tokens: join.expected_tokens,
                    arrived_tokens: join.arrived_tokens,
                },
            ))
        })
        .collect::<Result<_, _>>()?;
    let active_multi_instances = snapshot
        .active_multi_instances
        .into_iter()
        .map(active_multi_instance_from_wire)
        .collect::<Result<_, _>>()?;
    let active_boundary_subscriptions = snapshot
        .active_boundary_subscriptions
        .into_iter()
        .map(active_boundary_subscription_from_wire)
        .collect::<Result<_, _>>()?;
    let scope_state =
        scope_state_from_wire(snapshot.active_scopes, snapshot.scope_invocation_counters)?;
    let active_cases = snapshot
        .active_cases
        .into_iter()
        .map(active_case_from_wire)
        .collect::<Result<_, _>>()?;
    let resource_branch_id = if snapshot.resource_branch_id.is_empty() {
        None
    } else {
        Some(snapshot.resource_branch_id)
    };
    if !valid_resource_branch_scope(
        resource_branch_id.as_deref(),
        &snapshot.resource_branch_ancestry,
        snapshot.organization_version,
    ) {
        return Err(SnapshotCodecError::InvalidResourceBranchScope);
    }
    let active_child_workflows = snapshot
        .active_child_workflows
        .into_iter()
        .map(|child| {
            Ok((
                identifier(NodeId::new, child.node_id, "child_workflow.node_id")?,
                ActiveChildWorkflow {
                    child_instance_id: identifier(
                        InstanceId::new,
                        child.child_instance_id,
                        "child_workflow.child_instance_id",
                    )?,
                    called_workflow: identifier(
                        WorkflowType::new,
                        child.called_workflow,
                        "child_workflow.called_workflow",
                    )?,
                    called_version: optional_non_empty(child.called_version)
                        .map(|v| {
                            identifier(WorkflowVersion::new, v, "child_workflow.called_version")
                        })
                        .transpose()?,
                },
            ))
        })
        .collect::<Result<_, _>>()?;
    let node_loop_counts = snapshot
        .node_loop_counters
        .into_iter()
        .map(|counter| {
            Ok((
                identifier(NodeId::new, counter.node_id, "node_loop.node_id")?,
                counter.iterations,
            ))
        })
        .collect::<Result<_, _>>()?;
    let active_ad_hoc_subprocesses = snapshot
        .active_ad_hoc_sub_processes
        .into_iter()
        .map(|ad_hoc| {
            Ok((
                identifier(NodeId::new, ad_hoc.node_id, "ad_hoc.node_id")?,
                ActiveAdHocSubProcess {
                    scope_instance_id: identifier(
                        ScopeInstanceId::new,
                        ad_hoc.scope_instance_id,
                        "ad_hoc.scope_instance_id",
                    )?,
                    active_activities: ad_hoc
                        .active_activity_ids
                        .into_iter()
                        .map(|id| identifier(NodeId::new, id, "ad_hoc.active_activity_id"))
                        .collect::<Result<_, _>>()?,
                    completed_activities: ad_hoc
                        .completed_activity_ids
                        .into_iter()
                        .map(|id| identifier(NodeId::new, id, "ad_hoc.completed_activity_id"))
                        .collect::<Result<_, _>>()?,
                },
            ))
        })
        .collect::<Result<_, SnapshotCodecError>>()?;
    let workflow_version = identifier(
        WorkflowVersion::new,
        snapshot.workflow_version,
        "workflow_version",
    )?;
    Ok(SnapshotEnvelope {
        tenant_id: identifier(TenantId::new, snapshot.tenant_id, "tenant_id")?,
        instance_id: identifier(InstanceId::new, snapshot.instance_id, "instance_id")?,
        workflow_type: identifier(WorkflowType::new, snapshot.workflow_type, "workflow_type")?,
        workflow_version: workflow_version.clone(),
        state: InstanceState {
            lifecycle,
            sequence: snapshot.sequence,
            project_id: optional_non_empty(snapshot.project_id)
                .map(|v| identifier(bpmp_domain_core::ProjectId::new, v, "project_id"))
                .transpose()?,
            current_workflow_version: Some(workflow_version),
            resource_branch_id,
            resource_branch_ancestry: snapshot.resource_branch_ancestry,
            organization_version: snapshot.organization_version,
            parent_instance_id: optional_non_empty(snapshot.parent_instance_id)
                .map(|v| identifier(InstanceId::new, v, "parent_instance_id"))
                .transpose()?,
            parent_node_id: optional_non_empty(snapshot.parent_node_id)
                .map(|v| identifier(NodeId::new, v, "parent_node_id"))
                .transpose()?,
            root_instance_id: optional_non_empty(snapshot.root_instance_id)
                .map(|v| identifier(InstanceId::new, v, "root_instance_id"))
                .transpose()?,
            variables: snapshot
                .variables
                .into_iter()
                .map(workflow_variable_from_wire)
                .collect::<Result<_, _>>()?,
            active_tokens,
            pending_gateway_joins,
            active_multi_instances,
            active_boundary_subscriptions,
            active_scopes: scope_state.active_scopes,
            scope_invocation_counts: scope_state.invocation_counts,
            active_child_workflows,
            node_loop_counts,
            active_cases,
            active_ad_hoc_subprocesses,
        },
        config_version: identifier(
            ConfigVersion::new,
            snapshot.config_version,
            "config_version",
        )?,
        policy_version: identifier(
            PolicyVersion::new,
            snapshot.policy_version,
            "policy_version",
        )?,
        encryption_key_scope: identifier(
            KeyScope::new,
            snapshot.encryption_key_scope,
            "encryption_key_scope",
        )?,
    })
}

fn lifecycle_from_wire(
    lifecycle: i32,
    active_node_id: String,
    suspended_active_node_id: String,
) -> Result<Lifecycle, SnapshotCodecError> {
    match wire::WorkflowLifecycle::try_from(lifecycle)
        .map_err(|_| SnapshotCodecError::InvalidLifecycle(lifecycle))?
    {
        wire::WorkflowLifecycle::Initial
            if active_node_id.is_empty() && suspended_active_node_id.is_empty() =>
        {
            Ok(Lifecycle::Initial)
        }
        wire::WorkflowLifecycle::Active
            if !active_node_id.is_empty() && suspended_active_node_id.is_empty() =>
        {
            Ok(Lifecycle::Active {
                active_node: identifier(NodeId::new, active_node_id, "active_node_id")?,
            })
        }
        wire::WorkflowLifecycle::Suspended
            if active_node_id.is_empty() && !suspended_active_node_id.is_empty() =>
        {
            Ok(Lifecycle::Suspended {
                active_node: identifier(
                    NodeId::new,
                    suspended_active_node_id,
                    "suspended_active_node_id",
                )?,
            })
        }
        wire::WorkflowLifecycle::Completed
            if active_node_id.is_empty() && suspended_active_node_id.is_empty() =>
        {
            Ok(Lifecycle::Completed)
        }
        wire::WorkflowLifecycle::Cancelled
            if active_node_id.is_empty() && suspended_active_node_id.is_empty() =>
        {
            Ok(Lifecycle::Cancelled)
        }
        wire::WorkflowLifecycle::TerminatedForCompliance
            if active_node_id.is_empty() && suspended_active_node_id.is_empty() =>
        {
            Ok(Lifecycle::TerminatedForCompliance)
        }
        lifecycle => Err(SnapshotCodecError::InconsistentLifecycle(lifecycle)),
    }
}

struct DecodedScopeState {
    active_scopes: std::collections::BTreeMap<ScopeInstanceId, ActiveExecutionScope>,
    invocation_counts: std::collections::BTreeMap<NodeId, u64>,
}

fn scope_state_from_wire(
    active_scopes: Vec<wire::ActiveExecutionScope>,
    counters: Vec<wire::ScopeInvocationCounter>,
) -> Result<DecodedScopeState, SnapshotCodecError> {
    let active_scopes = active_scopes
        .into_iter()
        .map(active_execution_scope_from_wire)
        .collect::<Result<_, _>>()?;
    let counters = counters
        .into_iter()
        .map(|counter| {
            if counter.invocations == 0 {
                return Err(SnapshotCodecError::InvalidScopeState);
            }
            Ok((
                identifier(
                    NodeId::new,
                    counter.scope_node_id,
                    "scope_counter.scope_node_id",
                )?,
                counter.invocations,
            ))
        })
        .collect::<Result<_, _>>()?;
    Ok(DecodedScopeState {
        active_scopes,
        invocation_counts: counters,
    })
}

fn active_execution_scope_from_wire(
    scope: wire::ActiveExecutionScope,
) -> Result<(ScopeInstanceId, ActiveExecutionScope), SnapshotCodecError> {
    if scope.invocation == 0 {
        return Err(SnapshotCodecError::InvalidScopeState);
    }
    Ok((
        identifier(
            ScopeInstanceId::new,
            scope.scope_instance_id,
            "active_scope.scope_instance_id",
        )?,
        ActiveExecutionScope {
            scope_node_id: identifier(
                NodeId::new,
                scope.scope_node_id,
                "active_scope.scope_node_id",
            )?,
            start_node_id: identifier(
                NodeId::new,
                scope.start_node_id,
                "active_scope.start_node_id",
            )?,
            parent_scope_instance_id: scope
                .parent_scope_instance_id
                .map(|value| {
                    identifier(
                        ScopeInstanceId::new,
                        value,
                        "active_scope.parent_scope_instance_id",
                    )
                })
                .transpose()?,
            invocation: scope.invocation,
            local_variables: scope
                .local_variables
                .into_iter()
                .map(workflow_variable_from_wire)
                .collect::<Result<_, _>>()?,
            iteration: scope.iteration,
            retained_for_compensation: scope.retained_for_compensation,
            completed_activities: scope
                .completed_activities
                .into_iter()
                .map(|id| identifier(NodeId::new, id, "active_scope.completed_activity"))
                .collect::<Result<_, _>>()?,
        },
    ))
}

fn active_case_from_wire(
    active: wire::ActiveCase,
) -> Result<(CaseId, ActiveCase), SnapshotCodecError> {
    let lifecycle = match active.status.as_str() {
        "ACTIVE" => CaseLifecycle::Active,
        "COMPLETED" => CaseLifecycle::Completed,
        _ => return Err(SnapshotCodecError::InvalidCaseState),
    };
    let plan_items = active
        .plan_items
        .into_iter()
        .map(|item| {
            let kind = match item.kind.as_str() {
                "STAGE" => CasePlanItemKind::Stage,
                "MILESTONE" => CasePlanItemKind::Milestone,
                _ => return Err(SnapshotCodecError::InvalidCaseState),
            };
            let status = match item.status.as_str() {
                "AVAILABLE" => CasePlanItemStatus::Available,
                "ACTIVE" => CasePlanItemStatus::Active,
                "COMPLETED" => CasePlanItemStatus::Completed,
                _ => return Err(SnapshotCodecError::InvalidCaseState),
            };
            Ok((
                identifier(PlanItemId::new, item.plan_item_id, "case.plan_item_id")?,
                CasePlanItemState { kind, status },
            ))
        })
        .collect::<Result<_, _>>()?;
    Ok((
        identifier(CaseId::new, active.case_id, "case.case_id")?,
        ActiveCase {
            model_id: identifier(CaseModelId::new, active.case_model_id, "case.case_model_id")?,
            lifecycle,
            satisfied_sentries: active
                .satisfied_sentry_ids
                .into_iter()
                .map(|id| identifier(SentryId::new, id, "case.satisfied_sentry_id"))
                .collect::<Result<_, _>>()?,
            plan_items,
        },
    ))
}

const fn case_lifecycle_name(lifecycle: CaseLifecycle) -> &'static str {
    match lifecycle {
        CaseLifecycle::Active => "ACTIVE",
        CaseLifecycle::Completed => "COMPLETED",
    }
}

const fn case_plan_item_kind_name(kind: CasePlanItemKind) -> &'static str {
    match kind {
        CasePlanItemKind::Stage => "STAGE",
        CasePlanItemKind::Milestone => "MILESTONE",
    }
}

const fn case_plan_item_status_name(status: CasePlanItemStatus) -> &'static str {
    match status {
        CasePlanItemStatus::Available => "AVAILABLE",
        CasePlanItemStatus::Active => "ACTIVE",
        CasePlanItemStatus::Completed => "COMPLETED",
    }
}

fn workflow_variables_to_wire(
    variables: &BTreeMap<String, WorkflowValue>,
) -> Vec<wire::WorkflowVariable> {
    variables
        .iter()
        .map(|(name, value)| wire::WorkflowVariable {
            name: name.clone(),
            value: Some(workflow_value_to_wire(value)),
        })
        .collect()
}

fn workflow_value_to_wire(value: &WorkflowValue) -> wire::workflow_variable::Value {
    match value {
        WorkflowValue::Null => wire::workflow_variable::Value::NullValue(true),
        WorkflowValue::Boolean(value) => wire::workflow_variable::Value::BooleanValue(*value),
        WorkflowValue::Integer(value) => wire::workflow_variable::Value::IntegerValue(*value),
        WorkflowValue::Float(value) => wire::workflow_variable::Value::FloatValue(value.value()),
        WorkflowValue::Decimal(value) => wire::workflow_variable::Value::DecimalValue(value.clone()),
        WorkflowValue::String(value) => wire::workflow_variable::Value::StringValue(value.clone()),
        WorkflowValue::Timestamp(value) => {
            wire::workflow_variable::Value::TimestampEpochMs(*value)
        }
        WorkflowValue::List(items) => {
            wire::workflow_variable::Value::ListValue(workflow_value_list_to_wire(items))
        }
        WorkflowValue::Map(entries) => {
            wire::workflow_variable::Value::MapValue(wire::WorkflowValueMap {
                entries: workflow_variables_to_wire(entries),
            })
        }
    }
}

fn workflow_variable_from_wire(
    variable: wire::WorkflowVariable,
) -> Result<(String, WorkflowValue), SnapshotCodecError> {
    let name = non_empty(variable.name, "workflow_variable.name")?;
    let value = match variable
        .value
        .ok_or(SnapshotCodecError::MissingWorkflowVariableValue)?
    {
        wire::workflow_variable::Value::NullValue(_) => WorkflowValue::Null,
        wire::workflow_variable::Value::BooleanValue(value) => WorkflowValue::Boolean(value),
        wire::workflow_variable::Value::IntegerValue(value) => WorkflowValue::Integer(value),
        wire::workflow_variable::Value::FloatValue(value) => WorkflowValue::float(value)
            .map_err(|_| SnapshotCodecError::MissingWorkflowVariableValue)?,
        wire::workflow_variable::Value::DecimalValue(value) => WorkflowValue::decimal(value)
            .map_err(|_| SnapshotCodecError::MissingWorkflowVariableValue)?,
        wire::workflow_variable::Value::StringValue(value) => WorkflowValue::String(value),
        wire::workflow_variable::Value::TimestampEpochMs(value) => WorkflowValue::Timestamp(value),
        wire::workflow_variable::Value::ListValue(value) => workflow_value_list_from_wire(value)?,
        wire::workflow_variable::Value::MapValue(map) => WorkflowValue::Map(
            map.entries
                .into_iter()
                .map(workflow_variable_from_wire)
                .collect::<Result<_, _>>()?,
        ),
    };
    Ok((name, value))
}

fn active_multi_instance_from_wire(
    active: wire::ActiveMultiInstance,
) -> Result<(NodeId, ActiveMultiInstance), SnapshotCodecError> {
    if active.total_instances == 0
        || active.max_parallelism == 0
        || active.next_iteration > active.total_instances
        || active.max_parallelism > active.total_instances
    {
        return Err(SnapshotCodecError::InvalidMultiInstanceState);
    }
    let active_iterations = active.active_iterations.into_iter().collect();
    let completed_iterations = active.completed_iterations.into_iter().collect();
    let decoded = ActiveMultiInstance {
        task_type: identifier(TaskType::new, active.task_type, "multi_instance.task_type")?,
        mode: multi_instance_mode_from_wire(active.mode)?,
        total_instances: active.total_instances,
        next_iteration: active.next_iteration,
        max_parallelism: active.max_parallelism,
        item_variable: optional_non_empty(active.item_variable),
        items: active
            .items
            .into_iter()
            .map(workflow_value_item_from_wire)
            .collect::<Result<_, _>>()?,
        active_iterations,
        completed_iterations,
        iteration_outputs: active
            .iteration_outputs
            .into_iter()
            .map(|entry| {
                Ok((
                    entry.iteration,
                    entry
                        .outputs
                        .into_iter()
                        .map(workflow_variable_from_wire)
                        .collect::<Result<BTreeMap<_, _>, _>>()?,
                ))
            })
            .collect::<Result<BTreeMap<_, _>, SnapshotCodecError>>()?,
        iteration_scopes: active
            .iteration_scopes
            .into_iter()
            .map(|entry| {
                Ok((
                    entry.iteration,
                    identifier(
                        ScopeInstanceId::new,
                        entry.scope_instance_id,
                        "multi_instance.iteration_scope_id",
                    )?,
                ))
            })
            .collect::<Result<BTreeMap<_, _>, SnapshotCodecError>>()?,
    };
    validate_active_multi_instance(&decoded)?;
    Ok((
        identifier(NodeId::new, active.node_id, "multi_instance.node_id")?,
        decoded,
    ))
}

fn validate_active_multi_instance(active: &ActiveMultiInstance) -> Result<(), SnapshotCodecError> {
    let limit = active.total_instances;
    if active.active_iterations.len() > active.max_parallelism as usize
        || active
            .active_iterations
            .iter()
            .chain(&active.completed_iterations)
            .any(|iteration| *iteration >= limit || *iteration >= active.next_iteration)
        || !active
            .active_iterations
            .is_disjoint(&active.completed_iterations)
        || (!active.items.is_empty() && active.items.len() != limit as usize)
    {
        return Err(SnapshotCodecError::InvalidMultiInstanceState);
    }
    Ok(())
}

fn active_boundary_subscription_from_wire(
    subscription: wire::ActiveBoundarySubscription,
) -> Result<(NodeId, ActiveBoundarySubscription), SnapshotCodecError> {
    Ok((
        identifier(
            NodeId::new,
            subscription.boundary_event_id,
            "boundary_subscription.boundary_event_id",
        )?,
        ActiveBoundarySubscription {
            attached_node_id: identifier(
                NodeId::new,
                subscription.attached_node_id,
                "boundary_subscription.attached_node_id",
            )?,
            target_node_id: identifier(
                NodeId::new,
                subscription.target_node_id,
                "boundary_subscription.target_node_id",
            )?,
            cancel_activity: subscription.cancel_activity,
            trigger: boundary_trigger_from_wire(
                subscription.trigger_kind,
                subscription.trigger_reference,
            )?,
            armed_at_epoch_ms: subscription.armed_at_epoch_ms,
        },
    ))
}

fn workflow_value_list_to_wire(items: &[WorkflowValue]) -> wire::WorkflowValueList {
    wire::WorkflowValueList {
        items: items.iter().map(workflow_value_item_to_wire).collect(),
    }
}

fn workflow_value_item_to_wire(value: &WorkflowValue) -> wire::WorkflowValueItem {
    use wire::workflow_value_item::Value;
    let value = match value {
        WorkflowValue::Null => Value::NullValue(true),
        WorkflowValue::Boolean(value) => Value::BooleanValue(*value),
        WorkflowValue::Integer(value) => Value::IntegerValue(*value),
        WorkflowValue::Float(value) => Value::FloatValue(value.value()),
        WorkflowValue::Decimal(value) => Value::DecimalValue(value.clone()),
        WorkflowValue::String(value) => Value::StringValue(value.clone()),
        WorkflowValue::Timestamp(value) => Value::TimestampEpochMs(*value),
        WorkflowValue::List(items) => Value::ListValue(workflow_value_list_to_wire(items)),
        WorkflowValue::Map(entries) => Value::MapValue(wire::WorkflowValueMap {
            entries: workflow_variables_to_wire(entries),
        }),
    };
    wire::WorkflowValueItem { value: Some(value) }
}

fn workflow_value_list_from_wire(
    list: wire::WorkflowValueList,
) -> Result<WorkflowValue, SnapshotCodecError> {
    Ok(WorkflowValue::List(
        list.items
            .into_iter()
            .map(workflow_value_item_from_wire)
            .collect::<Result<_, _>>()?,
    ))
}

fn workflow_value_item_from_wire(
    item: wire::WorkflowValueItem,
) -> Result<WorkflowValue, SnapshotCodecError> {
    use wire::workflow_value_item::Value;
    match item
        .value
        .ok_or(SnapshotCodecError::MissingWorkflowVariableValue)?
    {
        Value::NullValue(_) => Ok(WorkflowValue::Null),
        Value::BooleanValue(value) => Ok(WorkflowValue::Boolean(value)),
        Value::IntegerValue(value) => Ok(WorkflowValue::Integer(value)),
        Value::FloatValue(value) => WorkflowValue::float(value)
            .map_err(|_| SnapshotCodecError::MissingWorkflowVariableValue),
        Value::DecimalValue(value) => WorkflowValue::decimal(value)
            .map_err(|_| SnapshotCodecError::MissingWorkflowVariableValue),
        Value::StringValue(value) => Ok(WorkflowValue::String(value)),
        Value::TimestampEpochMs(value) => Ok(WorkflowValue::Timestamp(value)),
        Value::ListValue(value) => workflow_value_list_from_wire(value),
        Value::MapValue(map) => Ok(WorkflowValue::Map(
            map.entries
                .into_iter()
                .map(workflow_variable_from_wire)
                .collect::<Result<_, _>>()?,
        )),
    }
}

const fn multi_instance_mode_to_wire(mode: MultiInstanceMode) -> wire::MultiInstanceMode {
    match mode {
        MultiInstanceMode::Sequential => wire::MultiInstanceMode::Sequential,
        MultiInstanceMode::Parallel => wire::MultiInstanceMode::Parallel,
    }
}

fn multi_instance_mode_from_wire(value: i32) -> Result<MultiInstanceMode, SnapshotCodecError> {
    match wire::MultiInstanceMode::try_from(value) {
        Ok(wire::MultiInstanceMode::Sequential) => Ok(MultiInstanceMode::Sequential),
        Ok(wire::MultiInstanceMode::Parallel) => Ok(MultiInstanceMode::Parallel),
        _ => Err(SnapshotCodecError::InvalidMultiInstanceMode(value)),
    }
}

fn boundary_trigger_to_wire(trigger: &BoundaryTrigger) -> (wire::BoundaryTriggerKind, String) {
    match trigger {
        BoundaryTrigger::Timer { kind, expression } => (
            match kind {
                BoundaryTimerKind::Date => wire::BoundaryTriggerKind::TimerDate,
                BoundaryTimerKind::Duration => wire::BoundaryTriggerKind::TimerDuration,
                BoundaryTimerKind::Cycle => wire::BoundaryTriggerKind::TimerCycle,
            },
            expression.clone(),
        ),
        BoundaryTrigger::Error { error_ref } => (
            wire::BoundaryTriggerKind::Error,
            error_ref.clone().unwrap_or_default(),
        ),
        BoundaryTrigger::Message { message_ref } => {
            (wire::BoundaryTriggerKind::Message, message_ref.clone())
        }
        BoundaryTrigger::Signal { signal_ref } => {
            (wire::BoundaryTriggerKind::Signal, signal_ref.clone())
        }
        BoundaryTrigger::Escalation { escalation_ref } => (
            wire::BoundaryTriggerKind::Escalation,
            escalation_ref.clone().unwrap_or_default(),
        ),
        BoundaryTrigger::Conditional { expression } => {
            (wire::BoundaryTriggerKind::Conditional, expression.clone())
        }
        BoundaryTrigger::Cancel => (wire::BoundaryTriggerKind::Cancel, String::new()),
    }
}

fn boundary_trigger_from_wire(
    kind: i32,
    reference: String,
) -> Result<BoundaryTrigger, SnapshotCodecError> {
    match wire::BoundaryTriggerKind::try_from(kind) {
        Ok(wire::BoundaryTriggerKind::TimerDate) => Ok(BoundaryTrigger::Timer {
            kind: BoundaryTimerKind::Date,
            expression: non_empty(reference, "boundary_subscription.trigger_reference")?,
        }),
        Ok(wire::BoundaryTriggerKind::TimerDuration) => Ok(BoundaryTrigger::Timer {
            kind: BoundaryTimerKind::Duration,
            expression: non_empty(reference, "boundary_subscription.trigger_reference")?,
        }),
        Ok(wire::BoundaryTriggerKind::TimerCycle) => Ok(BoundaryTrigger::Timer {
            kind: BoundaryTimerKind::Cycle,
            expression: non_empty(reference, "boundary_subscription.trigger_reference")?,
        }),
        Ok(wire::BoundaryTriggerKind::Error) => Ok(BoundaryTrigger::Error {
            error_ref: optional_non_empty(reference),
        }),
        Ok(wire::BoundaryTriggerKind::Message) => Ok(BoundaryTrigger::Message {
            message_ref: non_empty(reference, "boundary_subscription.trigger_reference")?,
        }),
        Ok(wire::BoundaryTriggerKind::Signal) => Ok(BoundaryTrigger::Signal {
            signal_ref: non_empty(reference, "boundary_subscription.trigger_reference")?,
        }),
        Ok(wire::BoundaryTriggerKind::Escalation) => Ok(BoundaryTrigger::Escalation {
            escalation_ref: optional_non_empty(reference),
        }),
        Ok(wire::BoundaryTriggerKind::Conditional) => Ok(BoundaryTrigger::Conditional {
            expression: non_empty(reference, "boundary_subscription.trigger_reference")?,
        }),
        Ok(wire::BoundaryTriggerKind::Cancel) => Ok(BoundaryTrigger::Cancel),
        _ => Err(SnapshotCodecError::InvalidBoundaryTriggerKind(kind)),
    }
}

fn optional_non_empty(value: String) -> Option<String> {
    (!value.trim().is_empty()).then_some(value)
}

fn non_empty(value: String, field: &'static str) -> Result<String, SnapshotCodecError> {
    if value.trim().is_empty() {
        Err(SnapshotCodecError::EmptyField(field))
    } else {
        Ok(value)
    }
}

fn identifier<T>(
    constructor: impl FnOnce(String) -> Result<T, IdentifierError>,
    value: String,
    field: &'static str,
) -> Result<T, SnapshotCodecError> {
    constructor(value).map_err(|source| SnapshotCodecError::Identifier { field, source })
}

#[derive(Debug, Error)]
pub enum SnapshotCodecError {
    #[error("snapshot bytes cannot be decoded: {0}")]
    Decode(String),
    #[error("unsupported snapshot schema version {0}")]
    UnsupportedSchema(u32),
    #[error("snapshot contains unknown lifecycle value {0}")]
    InvalidLifecycle(i32),
    #[error("snapshot lifecycle fields are inconsistent for {0:?}")]
    InconsistentLifecycle(wire::WorkflowLifecycle),
    #[error("snapshot field {0} must not be empty")]
    EmptyField(&'static str),
    #[error("workflow variable is missing a typed value")]
    MissingWorkflowVariableValue,
    #[error("snapshot token/join state is invalid")]
    InvalidTokenState,
    #[error("snapshot contains an invalid canonical branch scope")]
    InvalidResourceBranchScope,
    #[error("snapshot contains unknown multi-instance mode {0}")]
    InvalidMultiInstanceMode(i32),
    #[error("snapshot multi-instance state is invalid")]
    InvalidMultiInstanceState,
    #[error("snapshot retained scope state is invalid")]
    InvalidScopeState,
    #[error("snapshot CMMN case state is invalid")]
    InvalidCaseState,
    #[error("snapshot contains unknown boundary trigger kind {0}")]
    InvalidBoundaryTriggerKind(i32),
    #[error("invalid snapshot identifier in field {field}: {source}")]
    Identifier {
        field: &'static str,
        source: IdentifierError,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durable_active_snapshot_round_trips() {
        let expected = SnapshotEnvelope {
            tenant_id: TenantId::new("tenant-a").unwrap(),
            instance_id: InstanceId::new("instance-1").unwrap(),
            workflow_type: WorkflowType::new("order").unwrap(),
            workflow_version: WorkflowVersion::new("1").unwrap(),
            state: InstanceState {
                lifecycle: Lifecycle::Active {
                    active_node: NodeId::new("charge").unwrap(),
                },
                sequence: 100,
                project_id: None,
                current_workflow_version: Some(WorkflowVersion::new("1").unwrap()),
                resource_branch_id: Some("branch-17".into()),
                resource_branch_ancestry: Vec::new(),
                organization_version: 0,
                variables: [(
                    "recipients".into(),
                    WorkflowValue::List(vec![WorkflowValue::String("a".into())]),
                )]
                .into(),
                active_tokens: std::collections::BTreeMap::default(),
                pending_gateway_joins: std::collections::BTreeMap::default(),
                active_multi_instances: [(
                    NodeId::new("charge").unwrap(),
                    ActiveMultiInstance {
                        task_type: TaskType::new("charge-item").unwrap(),
                        mode: MultiInstanceMode::Parallel,
                        total_instances: 3,
                        next_iteration: 2,
                        max_parallelism: 2,
                        item_variable: Some("recipient".into()),
                        items: vec![
                            WorkflowValue::String("a".into()),
                            WorkflowValue::String("b".into()),
                            WorkflowValue::String("c".into()),
                        ],
                        active_iterations: std::collections::BTreeSet::from([1]),
                        completed_iterations: std::collections::BTreeSet::from([0]),
                        iteration_outputs: BTreeMap::new(),
                        iteration_scopes: BTreeMap::new(),
                    },
                )]
                .into(),
                active_boundary_subscriptions: [(
                    NodeId::new("timeout").unwrap(),
                    ActiveBoundarySubscription {
                        attached_node_id: NodeId::new("charge").unwrap(),
                        target_node_id: NodeId::new("recovery").unwrap(),
                        cancel_activity: true,
                        trigger: BoundaryTrigger::Timer {
                            kind: BoundaryTimerKind::Duration,
                            expression: "PT5M".into(),
                        },
                        armed_at_epoch_ms: 99,
                    },
                )]
                .into(),
                active_scopes: [(
                    ScopeInstanceId::new("review#1").unwrap(),
                    ActiveExecutionScope {
                        scope_node_id: NodeId::new("review").unwrap(),
                        start_node_id: NodeId::new("review-start").unwrap(),
                        parent_scope_instance_id: None,
                        invocation: 1,
                        local_variables: std::collections::BTreeMap::new(),
                        iteration: None,
                        retained_for_compensation: false,
                        completed_activities: Vec::new(),
                    },
                )]
                .into(),
                scope_invocation_counts: [(NodeId::new("review").unwrap(), 1)].into(),
                parent_instance_id: None,
                parent_node_id: None,
                root_instance_id: None,
                active_child_workflows: std::collections::BTreeMap::new(),
                node_loop_counts: std::collections::BTreeMap::new(),
                active_cases: [(
                    CaseId::new("case-1").unwrap(),
                    ActiveCase {
                        model_id: CaseModelId::new("claim").unwrap(),
                        lifecycle: CaseLifecycle::Active,
                        satisfied_sentries: [SentryId::new("documents-ready").unwrap()].into(),
                        plan_items: [(
                            PlanItemId::new("assessment").unwrap(),
                            CasePlanItemState {
                                kind: CasePlanItemKind::Stage,
                                status: CasePlanItemStatus::Active,
                            },
                        )]
                        .into(),
                    },
                )]
                .into(),
                active_ad_hoc_subprocesses: std::collections::BTreeMap::new(),
            },
            config_version: ConfigVersion::new("config-7").unwrap(),
            policy_version: PolicyVersion::new("policy-3").unwrap(),
            encryption_key_scope: KeyScope::new("tenant-a/operational").unwrap(),
        };

        assert_eq!(
            SnapshotCodec::decode(&SnapshotCodec::encode(&expected)).unwrap(),
            expected
        );
    }

    #[test]
    fn legacy_v3_snapshot_upcasts_to_v4_and_v4_fields_round_trip() {
        let mut envelope = SnapshotEnvelope {
            tenant_id: TenantId::new("tenant-a").unwrap(),
            instance_id: InstanceId::new("instance-child").unwrap(),
            workflow_type: WorkflowType::new("order").unwrap(),
            workflow_version: WorkflowVersion::new("1").unwrap(),
            state: InstanceState {
                lifecycle: Lifecycle::Suspended {
                    active_node: NodeId::new("charge").unwrap(),
                },
                sequence: 12,
                project_id: None,
                current_workflow_version: Some(WorkflowVersion::new("1").unwrap()),
                resource_branch_id: None,
                resource_branch_ancestry: Vec::new(),
                organization_version: 0,
                variables: [
                    (
                        "decimal".into(),
                        WorkflowValue::decimal("42.50".into()).unwrap(),
                    ),
                    ("null".into(), WorkflowValue::Null),
                ]
                .into(),
                active_tokens: std::collections::BTreeMap::new(),
                pending_gateway_joins: [(
                    NodeId::new("or_join").unwrap(),
                    bpmp_domain_core::PendingGatewayJoin {
                        expected_tokens: 0,
                        arrived_tokens: 1,
                    },
                )]
                .into(),
                active_multi_instances: std::collections::BTreeMap::new(),
                active_boundary_subscriptions: std::collections::BTreeMap::new(),
                active_scopes: [(
                    ScopeInstanceId::new("sub#1").unwrap(),
                    ActiveExecutionScope {
                        scope_node_id: NodeId::new("sub").unwrap(),
                        start_node_id: NodeId::new("sub_start").unwrap(),
                        parent_scope_instance_id: None,
                        invocation: 1,
                        local_variables: [("scoped".into(), WorkflowValue::Integer(7))].into(),
                        iteration: None,
                        retained_for_compensation: false,
                        completed_activities: Vec::new(),
                    },
                )]
                .into(),
                scope_invocation_counts: [(NodeId::new("sub").unwrap(), 1)].into(),
                parent_instance_id: Some(InstanceId::new("instance-parent").unwrap()),
                parent_node_id: Some(NodeId::new("call_sub").unwrap()),
                root_instance_id: Some(InstanceId::new("instance-root").unwrap()),
                active_child_workflows: [(
                    NodeId::new("call_nested").unwrap(),
                    bpmp_domain_core::ActiveChildWorkflow {
                        child_instance_id: InstanceId::new("instance-grandchild").unwrap(),
                        called_workflow: WorkflowType::new("grandchild").unwrap(),
                        called_version: Some(WorkflowVersion::new("3").unwrap()),
                    },
                )]
                .into(),
                node_loop_counts: [(NodeId::new("retry_task").unwrap(), 4)].into(),
                active_cases: std::collections::BTreeMap::new(),
                active_ad_hoc_subprocesses: std::collections::BTreeMap::new(),
            },
            config_version: ConfigVersion::new("config-7").unwrap(),
            policy_version: PolicyVersion::new("policy-3").unwrap(),
            encryption_key_scope: KeyScope::new("tenant-a/operational").unwrap(),
        };
        assert_eq!(
            SnapshotCodec::decode(&SnapshotCodec::encode(&envelope)).unwrap(),
            envelope
        );

        // Simulate a v3 wire snapshot by clearing v4 fields and downgrading schema_version to 3.
        envelope.state.lifecycle = Lifecycle::Active {
            active_node: NodeId::new("charge").unwrap(),
        };
        envelope.state.variables.clear();
        envelope.state.pending_gateway_joins.clear();
        envelope.state.active_scopes.clear();
        envelope.state.parent_instance_id = None;
        envelope.state.parent_node_id = None;
        envelope.state.root_instance_id = None;
        envelope.state.active_child_workflows.clear();
        envelope.state.node_loop_counts.clear();
        let mut wire_v3 = wire::WorkflowSnapshot::decode(SnapshotCodec::encode(&envelope).as_slice()).unwrap();
        wire_v3.schema_version = 3;
        assert_eq!(
            SnapshotCodec::decode(&wire_v3.encode_to_vec()).unwrap(),
            envelope
        );
    }
}
