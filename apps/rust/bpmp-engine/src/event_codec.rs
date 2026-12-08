use std::collections::BTreeMap;

use bpmp_contracts::engine::v1 as wire;
use bpmp_domain_core::{
    ActorId, BoundaryTimerKind, BoundaryTrigger, CaseId, CaseModelId, CasePlanItemKind,
    CasePlanItemStatus, CommandId, ConfigVersion, CorrelationId, DomainEvent, IdentifierError,
    IncidentKind, InstanceId, KeyScope, MigratedBoundarySubscription, MultiInstanceMode, NodeId,
    PlanItemId, PolicyVersion, ProjectId, ScopeInstanceId, SentryId, TaskType, TenantId,
    WorkflowType, WorkflowValue, WorkflowVersion,
};
use prost::Message;
use thiserror::Error;

use crate::{EVENT_SCHEMA_VERSION, EventEnvelope, EventMetadata};

pub struct EventCodec;

impl EventCodec {
    pub fn encode(event: &EventEnvelope) -> Vec<u8> {
        to_wire(event).encode_to_vec()
    }

    /// Decodes the durable event contract into validated domain types.
    ///
    /// # Errors
    ///
    /// Returns [`EventCodecError`] for malformed bytes, missing required messages,
    /// unsupported schema versions, or invalid identifiers.
    pub fn decode(bytes: &[u8]) -> Result<EventEnvelope, EventCodecError> {
        let envelope = wire::EventEnvelope::decode(bytes)
            .map_err(|error| EventCodecError::Decode(error.to_string()))?;
        from_wire(upcast(envelope)?)
    }
}

fn upcast(mut envelope: wire::EventEnvelope) -> Result<wire::EventEnvelope, EventCodecError> {
    let metadata = envelope
        .metadata
        .as_mut()
        .ok_or(EventCodecError::MissingMetadata)?;
    match metadata.schema_version {
        EVENT_SCHEMA_VERSION => Ok(envelope),
        // v0/v1 events are additive-compatible with v2.
        0 | 1 => {
            metadata.schema_version = EVENT_SCHEMA_VERSION;
            Ok(envelope)
        }
        version => Err(EventCodecError::UnsupportedSchema(version)),
    }
}

#[allow(clippy::too_many_lines)]
fn to_wire(envelope: &EventEnvelope) -> wire::EventEnvelope {
    let metadata = &envelope.metadata;
    let event = match &envelope.event {
        DomainEvent::CaseActivated {
            case_id,
            case_model_id,
            stage_ids,
            milestone_ids,
            ..
        } => wire::event_envelope::Event::CaseActivated(wire::CaseActivated {
            case_id: case_id.to_string(),
            case_type: case_model_id.to_string(),
            stage_ids: stage_ids.iter().map(ToString::to_string).collect(),
            milestone_ids: milestone_ids.iter().map(ToString::to_string).collect(),
        }),
        DomainEvent::CaseSentrySatisfied {
            case_id, sentry_id, ..
        } => wire::event_envelope::Event::CaseSentrySatisfied(wire::CaseSentrySatisfied {
            case_id: case_id.to_string(),
            sentry_id: sentry_id.to_string(),
        }),
        DomainEvent::CasePlanItemTransitioned {
            case_id,
            plan_item_id,
            kind,
            status,
            satisfied_sentry_ids,
            ..
        } => {
            wire::event_envelope::Event::CasePlanItemTransitioned(wire::CasePlanItemTransitioned {
                case_id: case_id.to_string(),
                plan_item_id: plan_item_id.to_string(),
                plan_item_kind: case_plan_item_kind_name(*kind).into(),
                status: case_plan_item_status_name(*status).into(),
                satisfied_sentry_ids: satisfied_sentry_ids
                    .iter()
                    .map(ToString::to_string)
                    .collect(),
            })
        }
        DomainEvent::CaseCompleted { case_id, .. } => {
            wire::event_envelope::Event::CaseCompleted(wire::CaseCompleted {
                case_id: case_id.to_string(),
            })
        }
        DomainEvent::WorkflowStarted {
            tenant_id,
            workflow_type,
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
        } => wire::event_envelope::Event::WorkflowStarted(wire::WorkflowStarted {
            tenant_id: tenant_id.to_string(),
            workflow_type: workflow_type.to_string(),
            workflow_version: workflow_version.to_string(),
            start_node_id: start_node_id.to_string(),
            resource_branch_id: resource_branch_id.clone().unwrap_or_default(),
            resource_branch_ancestry: resource_branch_ancestry.clone(),
            organization_version: *organization_version,
            parent_instance_id: parent_instance_id
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_default(),
            parent_node_id: parent_node_id
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_default(),
            root_instance_id: root_instance_id
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_default(),
            initial_variables: workflow_variables_to_wire(initial_variables),
        }),
        DomainEvent::ServiceTaskActivated {
            node_id, task_type, ..
        } => wire::event_envelope::Event::ServiceTaskActivated(wire::ServiceTaskActivated {
            node_id: node_id.to_string(),
            task_type: task_type.to_string(),
        }),
        DomainEvent::ServiceTaskCompleted {
            node_id, outputs, ..
        } => wire::event_envelope::Event::ServiceTaskCompleted(wire::ServiceTaskCompleted {
            node_id: node_id.to_string(),
            outputs: outputs
                .iter()
                .map(|(name, value)| wire::WorkflowVariable {
                    name: name.clone(),
                    value: Some(workflow_value_to_wire(value)),
                })
                .collect(),
        }),
        DomainEvent::UserTaskActivated {
            node_id,
            task_type,
            assignment_policy_ref,
            form_key,
            ..
        } => wire::event_envelope::Event::UserTaskActivated(wire::UserTaskActivated {
            node_id: node_id.to_string(),
            task_type: task_type.to_string(),
            assignment_policy_ref: assignment_policy_ref.clone(),
            form_key: form_key.clone().unwrap_or_default(),
        }),
        DomainEvent::UserTaskCompleted {
            node_id,
            decision,
            form_version_id,
            result_variable,
            outputs,
            ..
        } => wire::event_envelope::Event::UserTaskCompleted(wire::UserTaskCompleted {
            node_id: node_id.to_string(),
            decision: decision.clone(),
            result_variable: result_variable.clone(),
            form_version_id: form_version_id.clone(),
            outputs: workflow_variables_to_wire(outputs),
        }),
        DomainEvent::UserTaskCancelled {
            node_id, reason, ..
        } => wire::event_envelope::Event::UserTaskCancelled(wire::UserTaskCancelled {
            node_id: node_id.to_string(),
            reason: reason.clone(),
        }),
        DomainEvent::ScriptTaskActivated {
            node_id,
            task_type,
            implementation_ref,
            implementation_version,
            ..
        } => wire::event_envelope::Event::ScriptTaskActivated(wire::ScriptTaskActivated {
            node_id: node_id.to_string(),
            task_type: task_type.to_string(),
            implementation_ref: implementation_ref.clone(),
            implementation_version: implementation_version.clone(),
        }),
        DomainEvent::ScriptTaskCompleted {
            node_id, outputs, ..
        } => wire::event_envelope::Event::ScriptTaskCompleted(wire::ScriptTaskCompleted {
            node_id: node_id.to_string(),
            outputs: workflow_variables_to_wire(outputs),
        }),
        DomainEvent::DecisionTaskEvaluated {
            node_id,
            decision_table_id,
            outputs,
            ..
        } => wire::event_envelope::Event::DecisionTaskEvaluated(wire::DecisionTaskEvaluated {
            node_id: node_id.to_string(),
            decision_table_id: decision_table_id.clone(),
            outputs: workflow_variables_to_wire(outputs),
        }),
        DomainEvent::GatewaySplitActivated {
            gateway_id,
            join_gateway_id,
            selected_targets,
            ..
        } => wire::event_envelope::Event::GatewaySplitActivated(wire::GatewaySplitActivated {
            gateway_id: gateway_id.to_string(),
            join_gateway_id: join_gateway_id
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_default(),
            selected_target_node_ids: selected_targets.iter().map(ToString::to_string).collect(),
        }),
        DomainEvent::GatewayTokenArrived { gateway_id, .. } => {
            wire::event_envelope::Event::GatewayTokenArrived(wire::GatewayTokenArrived {
                gateway_id: gateway_id.to_string(),
            })
        }
        DomainEvent::GatewayJoined { gateway_id, .. } => {
            wire::event_envelope::Event::GatewayJoined(wire::GatewayJoined {
                gateway_id: gateway_id.to_string(),
            })
        }
        DomainEvent::BoundaryEventArmed {
            boundary_event_id,
            attached_node_id,
            target_node_id,
            cancel_activity,
            trigger,
            ..
        } => {
            let (trigger_kind, trigger_reference) = boundary_trigger_to_wire(trigger);
            wire::event_envelope::Event::BoundaryEventArmed(wire::BoundaryEventArmed {
                boundary_event_id: boundary_event_id.to_string(),
                attached_node_id: attached_node_id.to_string(),
                target_node_id: target_node_id.to_string(),
                cancel_activity: *cancel_activity,
                trigger_kind: trigger_kind.into(),
                trigger_reference,
            })
        }
        DomainEvent::BoundaryEventsDisarmed {
            attached_node_id,
            boundary_event_ids,
            ..
        } => wire::event_envelope::Event::BoundaryEventsDisarmed(wire::BoundaryEventsDisarmed {
            attached_node_id: attached_node_id.to_string(),
            boundary_event_ids: boundary_event_ids.iter().map(ToString::to_string).collect(),
        }),
        DomainEvent::MultiInstanceStarted {
            node_id,
            task_type,
            mode,
            total_instances,
            max_parallelism,
            item_variable,
            items,
            ..
        } => wire::event_envelope::Event::MultiInstanceStarted(wire::MultiInstanceStarted {
            node_id: node_id.to_string(),
            task_type: task_type.to_string(),
            mode: multi_instance_mode_to_wire(*mode).into(),
            total_instances: *total_instances,
            max_parallelism: *max_parallelism,
            item_variable: item_variable.clone().unwrap_or_default(),
            items: items.iter().map(workflow_value_item_to_wire).collect(),
        }),
        DomainEvent::MultiInstanceIterationActivated {
            node_id,
            task_type,
            iteration,
            item,
            ..
        } => wire::event_envelope::Event::MultiInstanceIterationActivated(
            wire::MultiInstanceIterationActivated {
                node_id: node_id.to_string(),
                task_type: task_type.to_string(),
                iteration: *iteration,
                item: item.as_ref().map(workflow_value_item_to_wire),
            },
        ),
        DomainEvent::MultiInstanceIterationCompleted {
            node_id,
            iteration,
            outputs,
            ..
        } => wire::event_envelope::Event::MultiInstanceIterationCompleted(
            wire::MultiInstanceIterationCompleted {
                node_id: node_id.to_string(),
                iteration: *iteration,
                outputs: workflow_variables_to_wire(outputs),
            },
        ),
        DomainEvent::MultiInstanceCompleted {
            node_id,
            completion_condition_satisfied,
            cancelled_iterations,
            ..
        } => wire::event_envelope::Event::MultiInstanceCompleted(wire::MultiInstanceCompleted {
            node_id: node_id.to_string(),
            completion_condition_satisfied: *completion_condition_satisfied,
            cancelled_iterations: cancelled_iterations.clone(),
        }),
        DomainEvent::BoundaryEventTriggered {
            boundary_event_id,
            attached_node_id,
            target_node_id,
            cancel_activity,
            cancelled_iterations,
            cancelled_task_tokens,
            ..
        } => wire::event_envelope::Event::BoundaryEventTriggered(wire::BoundaryEventTriggered {
            boundary_event_id: boundary_event_id.to_string(),
            attached_node_id: attached_node_id.to_string(),
            target_node_id: target_node_id.to_string(),
            cancel_activity: *cancel_activity,
            cancelled_iterations: cancelled_iterations.clone(),
            cancelled_task_tokens: *cancelled_task_tokens,
        }),
        DomainEvent::ScopeEntered {
            scope_instance_id,
            scope_node_id,
            start_node_id,
            parent_scope_instance_id,
            invocation,
            ..
        } => wire::event_envelope::Event::ScopeEntered(wire::ScopeEntered {
            scope_instance_id: scope_instance_id.to_string(),
            scope_node_id: scope_node_id.to_string(),
            start_node_id: start_node_id.to_string(),
            parent_scope_instance_id: parent_scope_instance_id.as_ref().map(ToString::to_string),
            invocation: *invocation,
        }),
        DomainEvent::ScopeCompleted {
            scope_instance_id,
            scope_node_id,
            end_node_id,
            ..
        } => wire::event_envelope::Event::ScopeCompleted(wire::ScopeCompleted {
            scope_instance_id: scope_instance_id.to_string(),
            scope_node_id: scope_node_id.to_string(),
            end_node_id: end_node_id.to_string(),
        }),
        DomainEvent::WorkflowBranchCompleted { end_node_id, .. } => {
            wire::event_envelope::Event::WorkflowBranchCompleted(wire::WorkflowBranchCompleted {
                end_node_id: end_node_id.to_string(),
            })
        }
        DomainEvent::WorkflowCompleted { .. } => {
            wire::event_envelope::Event::WorkflowCompleted(wire::WorkflowCompleted {})
        }
        DomainEvent::WorkflowTerminatedForCompliance {
            policy_id,
            request_digest,
            reason_code,
            reconciliation_count,
            ..
        } => wire::event_envelope::Event::WorkflowTerminatedForCompliance(
            wire::WorkflowTerminatedForCompliance {
                policy_id: policy_id.clone(),
                request_digest: request_digest.to_vec(),
                reason_code: reason_code.clone(),
                reconciliation_count: *reconciliation_count,
            },
        ),
        DomainEvent::WorkflowSuspended { reason, .. } => {
            wire::event_envelope::Event::WorkflowSuspended(wire::WorkflowSuspended {
                reason: reason.clone(),
            })
        }
        DomainEvent::WorkflowResumed { .. } => {
            wire::event_envelope::Event::WorkflowResumed(wire::WorkflowResumed {})
        }
        DomainEvent::WorkflowCancelled { reason, .. } => {
            wire::event_envelope::Event::WorkflowCancelled(wire::WorkflowCancelled {
                reason: reason.clone(),
            })
        }
        DomainEvent::VariablesUpdated {
            scope_instance_id,
            variables,
            local,
            ..
        } => wire::event_envelope::Event::VariablesUpdated(wire::VariablesUpdated {
            scope_instance_id: scope_instance_id
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_default(),
            variables: workflow_variables_to_wire(variables),
            local: *local,
        }),
        DomainEvent::ScopeCancelled {
            scope_instance_id,
            scope_node_id,
            reason,
            ..
        } => wire::event_envelope::Event::ScopeCancelled(wire::ScopeCancelled {
            scope_instance_id: scope_instance_id.to_string(),
            scope_node_id: scope_node_id.to_string(),
            reason: reason.clone(),
        }),
        DomainEvent::ChildWorkflowRequested {
            node_id,
            called_workflow,
            called_version,
            child_instance_id,
            root_instance_id,
            input_variables,
            ..
        } => wire::event_envelope::Event::ChildWorkflowRequested(wire::ChildWorkflowRequested {
            node_id: node_id.to_string(),
            called_workflow: called_workflow.to_string(),
            called_version: called_version
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_default(),
            child_instance_id: child_instance_id.to_string(),
            root_instance_id: root_instance_id
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_default(),
            input_variables: workflow_variables_to_wire(input_variables),
        }),
        DomainEvent::ChildWorkflowCompleted {
            node_id,
            child_instance_id,
            outputs,
            ..
        } => wire::event_envelope::Event::ChildWorkflowCompleted(wire::ChildWorkflowCompleted {
            node_id: node_id.to_string(),
            child_instance_id: child_instance_id.to_string(),
            outputs: workflow_variables_to_wire(outputs),
        }),
        DomainEvent::ChildWorkflowCancelRequested {
            node_id,
            child_instance_id,
            reason,
            ..
        } => wire::event_envelope::Event::ChildWorkflowCancelRequested(
            wire::ChildWorkflowCancelRequested {
                node_id: node_id.to_string(),
                child_instance_id: child_instance_id.to_string(),
                reason: reason.clone(),
            },
        ),
        DomainEvent::ErrorPropagated {
            origin_node_id,
            error_code,
            handled_by_boundary_event_id,
            ..
        } => wire::event_envelope::Event::ErrorPropagated(wire::ErrorPropagated {
            origin_node_id: origin_node_id.to_string(),
            error_code: error_code.clone(),
            handled_by_boundary_event_id: handled_by_boundary_event_id.to_string(),
        }),
        DomainEvent::SignalBroadcasted {
            origin_node_id,
            signal_ref,
            variables,
            ..
        } => wire::event_envelope::Event::SignalBroadcasted(wire::SignalBroadcasted {
            origin_node_id: origin_node_id.to_string(),
            signal_ref: signal_ref.clone(),
            variables: workflow_variables_to_wire(variables),
        }),
        DomainEvent::EscalationPropagated {
            origin_node_id,
            escalation_code,
            handled_by_node_id,
            ..
        } => wire::event_envelope::Event::EscalationPropagated(wire::EscalationPropagated {
            origin_node_id: origin_node_id.to_string(),
            escalation_code: escalation_code.clone(),
            handled_by_node_id: handled_by_node_id.to_string(),
        }),
        DomainEvent::CompensationTriggered {
            origin_node_id,
            activity_id,
            ..
        } => wire::event_envelope::Event::CompensationTriggered(wire::CompensationTriggered {
            origin_node_id: origin_node_id.to_string(),
            activity_id: activity_id
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_default(),
        }),
        DomainEvent::LifecycleListenerTriggered {
            node_id,
            event_kind,
            listener_ref,
            implementation_version,
            ..
        } => wire::event_envelope::Event::LifecycleListenerTriggered(
            wire::LifecycleListenerTriggered {
                node_id: node_id
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_default(),
                event_kind: listener_event_name(*event_kind).to_owned(),
                listener_ref: listener_ref.clone(),
                implementation_version: implementation_version.clone(),
            },
        ),
        DomainEvent::ProcessInstanceMigrated {
            from_workflow_version,
            to_workflow_version,
            applied_mappings,
            additional_variables,
            disarmed_boundary_event_ids,
            armed_boundary_events,
            ..
        } => wire::event_envelope::Event::ProcessInstanceMigrated(wire::ProcessInstanceMigrated {
            from_workflow_version: from_workflow_version.to_string(),
            to_workflow_version: to_workflow_version.to_string(),
            applied_mappings: applied_mappings
                .iter()
                .map(|(from_node_id, to_node_id)| wire::ActivityMigrationMapping {
                    from_node_id: from_node_id.to_string(),
                    to_node_id: to_node_id.to_string(),
                })
                .collect(),
            additional_variables: workflow_variables_to_wire(additional_variables),
            disarmed_boundary_event_ids: disarmed_boundary_event_ids
                .iter()
                .map(ToString::to_string)
                .collect(),
            armed_boundary_events: armed_boundary_events
                .iter()
                .map(|armed| {
                    let (trigger_kind, trigger_reference) =
                        boundary_trigger_to_wire(&armed.trigger);
                    wire::BoundaryEventArmed {
                        boundary_event_id: armed.boundary_event_id.to_string(),
                        attached_node_id: armed.attached_node_id.to_string(),
                        target_node_id: armed.target_node_id.to_string(),
                        cancel_activity: armed.cancel_activity,
                        trigger_kind: trigger_kind.into(),
                        trigger_reference,
                    }
                })
                .collect(),
        }),
        DomainEvent::TransactionCancelled {
            transaction_node_id,
            scope_instance_id,
            compensated_activity_ids,
            handled_by_boundary_event_id,
            ..
        } => wire::event_envelope::Event::TransactionCancelled(wire::TransactionCancelled {
            transaction_node_id: transaction_node_id.to_string(),
            scope_instance_id: scope_instance_id.to_string(),
            compensated_activity_ids: compensated_activity_ids
                .iter()
                .map(ToString::to_string)
                .collect(),
            handled_by_boundary_event_id: handled_by_boundary_event_id.to_string(),
        }),
        DomainEvent::AdHocSubProcessEntered {
            node_id,
            scope_instance_id,
            ..
        } => wire::event_envelope::Event::AdHocSubProcessEntered(wire::AdHocSubProcessEntered {
            node_id: node_id.to_string(),
            scope_instance_id: scope_instance_id.to_string(),
        }),
        DomainEvent::AdHocActivityActivated {
            ad_hoc_node_id,
            scope_instance_id,
            activity_node_id,
            ..
        } => wire::event_envelope::Event::AdHocActivityActivated(wire::AdHocActivityActivated {
            ad_hoc_node_id: ad_hoc_node_id.to_string(),
            scope_instance_id: scope_instance_id.to_string(),
            activity_node_id: activity_node_id.to_string(),
        }),
        DomainEvent::AdHocSubProcessCompleted {
            ad_hoc_node_id,
            scope_instance_id,
            cancelled_activity_ids,
            ..
        } => {
            wire::event_envelope::Event::AdHocSubProcessCompleted(wire::AdHocSubProcessCompleted {
                ad_hoc_node_id: ad_hoc_node_id.to_string(),
                scope_instance_id: scope_instance_id.to_string(),
                cancelled_activity_ids: cancelled_activity_ids
                    .iter()
                    .map(ToString::to_string)
                    .collect(),
            })
        }
        DomainEvent::WorkflowInstanceModified {
            cancelled_node_ids,
            activated_node_ids,
            variables,
            reason,
            ..
        } => wire::event_envelope::Event::WorkflowInstanceModified(wire::WorkflowInstanceModified {
            cancelled_node_ids: cancelled_node_ids.iter().map(ToString::to_string).collect(),
            activated_node_ids: activated_node_ids.iter().map(ToString::to_string).collect(),
            variables: workflow_variables_to_wire(variables),
            reason: reason.clone(),
        }),
        DomainEvent::IncidentRaised {
            incident_id,
            node_id,
            kind,
            message,
            ..
        } => wire::event_envelope::Event::IncidentRaised(wire::IncidentRaised {
            incident_id: incident_id.clone(),
            node_id: node_id.to_string(),
            kind: incident_kind_to_wire(*kind).to_owned(),
            message: message.clone(),
        }),
        DomainEvent::IncidentResolved {
            incident_id,
            resolved_by,
            ..
        } => wire::event_envelope::Event::IncidentResolved(wire::IncidentResolved {
            incident_id: incident_id.clone(),
            resolved_by: resolved_by.clone(),
        }),
    };
    wire::EventEnvelope {
        metadata: Some(wire::EventMetadata {
            event_id: metadata.event_id.clone(),
            tenant_id: metadata.tenant_id.to_string(),
            instance_id: metadata.instance_id.to_string(),
            sequence: metadata.sequence,
            schema_version: metadata.schema_version,
            correlation_id: metadata.correlation_id.to_string(),
            causation_command_id: metadata.causation_command_id.to_string(),
            occurred_at_epoch_ms: metadata.occurred_at_epoch_ms,
            config_version: metadata.config_version.to_string(),
            policy_version: metadata.policy_version.to_string(),
            actor_id: metadata.actor_id.to_string(),
            encryption_key_scope: metadata.encryption_key_scope.to_string(),
            workflow_type: metadata.workflow_type.to_string(),
            workflow_version: metadata.workflow_version.to_string(),
            project_id: metadata
                .project_id
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_default(),
        }),
        event: Some(event),
    }
}

#[allow(clippy::too_many_lines)]
fn from_wire(envelope: wire::EventEnvelope) -> Result<EventEnvelope, EventCodecError> {
    let metadata = envelope.metadata.ok_or(EventCodecError::MissingMetadata)?;
    if metadata.schema_version != EVENT_SCHEMA_VERSION {
        return Err(EventCodecError::UnsupportedSchema(metadata.schema_version));
    }
    let occurred_at_epoch_ms = metadata.occurred_at_epoch_ms;
    let metadata_tenant_id = identifier(TenantId::new, metadata.tenant_id.clone(), "tenant_id")?;
    let event = match envelope.event.ok_or(EventCodecError::MissingEvent)? {
        wire::event_envelope::Event::WorkflowStarted(started) => {
            let branch_id = if started.resource_branch_id.is_empty() {
                None
            } else {
                Some(started.resource_branch_id)
            };
            if !valid_resource_branch_scope(
                branch_id.as_deref(),
                &started.resource_branch_ancestry,
                started.organization_version,
            ) {
                return Err(EventCodecError::InvalidResourceBranchScope);
            }
            DomainEvent::WorkflowStarted {
                tenant_id: identifier(
                    TenantId::new,
                    started.tenant_id,
                    "workflow_started.tenant_id",
                )?,
                workflow_type: identifier(
                    WorkflowType::new,
                    started.workflow_type,
                    "workflow_type",
                )?,
                workflow_version: identifier(
                    WorkflowVersion::new,
                    started.workflow_version,
                    "workflow_version",
                )?,
                start_node_id: identifier(NodeId::new, started.start_node_id, "start_node_id")?,
                initial_variables: workflow_variables_from_wire(started.initial_variables)?,
                resource_branch_id: branch_id,
                resource_branch_ancestry: started.resource_branch_ancestry,
                organization_version: started.organization_version,
                parent_instance_id: optional_non_empty(started.parent_instance_id)
                    .map(|v| identifier(InstanceId::new, v, "parent_instance_id"))
                    .transpose()?,
                parent_node_id: optional_non_empty(started.parent_node_id)
                    .map(|v| identifier(NodeId::new, v, "parent_node_id"))
                    .transpose()?,
                root_instance_id: optional_non_empty(started.root_instance_id)
                    .map(|v| identifier(InstanceId::new, v, "root_instance_id"))
                    .transpose()?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::ServiceTaskActivated(activated) => {
            DomainEvent::ServiceTaskActivated {
                node_id: identifier(NodeId::new, activated.node_id, "node_id")?,
                task_type: identifier(TaskType::new, activated.task_type, "task_type")?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::ServiceTaskCompleted(completed) => {
            DomainEvent::ServiceTaskCompleted {
                node_id: identifier(NodeId::new, completed.node_id, "node_id")?,
                outputs: completed
                    .outputs
                    .into_iter()
                    .map(workflow_variable_from_wire)
                    .collect::<Result<_, _>>()?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::UserTaskActivated(activated) => {
            DomainEvent::UserTaskActivated {
                node_id: identifier(NodeId::new, activated.node_id, "node_id")?,
                task_type: identifier(TaskType::new, activated.task_type, "task_type")?,
                assignment_policy_ref: non_empty(
                    activated.assignment_policy_ref,
                    "assignment_policy_ref",
                )?,
                form_key: optional_non_empty(activated.form_key),
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::UserTaskCompleted(completed) => {
            DomainEvent::UserTaskCompleted {
                node_id: identifier(NodeId::new, completed.node_id, "node_id")?,
                decision: non_empty(completed.decision, "decision")?,
                form_version_id: completed.form_version_id,
                result_variable: non_empty(completed.result_variable, "result_variable")?,
                outputs: workflow_variables_from_wire(completed.outputs)?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::ScriptTaskActivated(activated) => {
            DomainEvent::ScriptTaskActivated {
                node_id: identifier(NodeId::new, activated.node_id, "node_id")?,
                task_type: identifier(TaskType::new, activated.task_type, "task_type")?,
                implementation_ref: non_empty(activated.implementation_ref, "implementation_ref")?,
                implementation_version: non_empty(
                    activated.implementation_version,
                    "implementation_version",
                )?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::ScriptTaskCompleted(completed) => {
            DomainEvent::ScriptTaskCompleted {
                node_id: identifier(NodeId::new, completed.node_id, "node_id")?,
                outputs: workflow_variables_from_wire(completed.outputs)?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::DecisionTaskEvaluated(evaluated) => {
            DomainEvent::DecisionTaskEvaluated {
                node_id: identifier(NodeId::new, evaluated.node_id, "node_id")?,
                decision_table_id: non_empty(evaluated.decision_table_id, "decision_table_id")?,
                outputs: evaluated
                    .outputs
                    .into_iter()
                    .map(workflow_variable_from_wire)
                    .collect::<Result<_, _>>()?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::GatewaySplitActivated(activated) => {
            DomainEvent::GatewaySplitActivated {
                gateway_id: identifier(NodeId::new, activated.gateway_id, "gateway_id")?,
                join_gateway_id: optional_non_empty(activated.join_gateway_id)
                    .map(|v| identifier(NodeId::new, v, "join_gateway_id"))
                    .transpose()?,
                selected_targets: activated
                    .selected_target_node_ids
                    .into_iter()
                    .map(|target| identifier(NodeId::new, target, "selected_target_node_id"))
                    .collect::<Result<_, _>>()?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::GatewayTokenArrived(arrived) => {
            DomainEvent::GatewayTokenArrived {
                gateway_id: identifier(NodeId::new, arrived.gateway_id, "gateway_id")?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::GatewayJoined(joined) => DomainEvent::GatewayJoined {
            gateway_id: identifier(NodeId::new, joined.gateway_id, "gateway_id")?,
            occurred_at_epoch_ms,
        },
        wire::event_envelope::Event::BoundaryEventArmed(armed) => DomainEvent::BoundaryEventArmed {
            boundary_event_id: identifier(
                NodeId::new,
                armed.boundary_event_id,
                "boundary_event_id",
            )?,
            attached_node_id: identifier(NodeId::new, armed.attached_node_id, "attached_node_id")?,
            target_node_id: identifier(NodeId::new, armed.target_node_id, "target_node_id")?,
            cancel_activity: armed.cancel_activity,
            trigger: boundary_trigger_from_wire(armed.trigger_kind, armed.trigger_reference)?,
            occurred_at_epoch_ms,
        },
        wire::event_envelope::Event::BoundaryEventsDisarmed(disarmed) => {
            DomainEvent::BoundaryEventsDisarmed {
                attached_node_id: identifier(
                    NodeId::new,
                    disarmed.attached_node_id,
                    "attached_node_id",
                )?,
                boundary_event_ids: disarmed
                    .boundary_event_ids
                    .into_iter()
                    .map(|id| identifier(NodeId::new, id, "boundary_event_id"))
                    .collect::<Result<_, _>>()?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::MultiInstanceStarted(started) => {
            DomainEvent::MultiInstanceStarted {
                node_id: identifier(NodeId::new, started.node_id, "node_id")?,
                task_type: identifier(TaskType::new, started.task_type, "task_type")?,
                mode: multi_instance_mode_from_wire(started.mode)?,
                total_instances: started.total_instances,
                max_parallelism: positive(started.max_parallelism, "max_parallelism")?,
                item_variable: optional_non_empty(started.item_variable),
                items: started
                    .items
                    .into_iter()
                    .map(workflow_value_item_from_wire)
                    .collect::<Result<_, _>>()?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::MultiInstanceIterationActivated(activated) => {
            DomainEvent::MultiInstanceIterationActivated {
                node_id: identifier(NodeId::new, activated.node_id, "node_id")?,
                task_type: identifier(TaskType::new, activated.task_type, "task_type")?,
                iteration: activated.iteration,
                item: activated
                    .item
                    .map(workflow_value_item_from_wire)
                    .transpose()?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::MultiInstanceIterationCompleted(completed) => {
            DomainEvent::MultiInstanceIterationCompleted {
                node_id: identifier(NodeId::new, completed.node_id, "node_id")?,
                iteration: completed.iteration,
                outputs: workflow_variables_from_wire(completed.outputs)?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::MultiInstanceCompleted(completed) => {
            DomainEvent::MultiInstanceCompleted {
                node_id: identifier(NodeId::new, completed.node_id, "node_id")?,
                completion_condition_satisfied: completed.completion_condition_satisfied,
                cancelled_iterations: completed.cancelled_iterations,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::BoundaryEventTriggered(triggered) => {
            DomainEvent::BoundaryEventTriggered {
                boundary_event_id: identifier(
                    NodeId::new,
                    triggered.boundary_event_id,
                    "boundary_event_id",
                )?,
                attached_node_id: identifier(
                    NodeId::new,
                    triggered.attached_node_id,
                    "attached_node_id",
                )?,
                target_node_id: identifier(
                    NodeId::new,
                    triggered.target_node_id,
                    "target_node_id",
                )?,
                cancel_activity: triggered.cancel_activity,
                cancelled_iterations: triggered.cancelled_iterations,
                cancelled_task_tokens: triggered.cancelled_task_tokens,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::ScopeEntered(entered) => DomainEvent::ScopeEntered {
            scope_instance_id: identifier(
                ScopeInstanceId::new,
                entered.scope_instance_id,
                "scope_instance_id",
            )?,
            scope_node_id: identifier(NodeId::new, entered.scope_node_id, "scope_node_id")?,
            start_node_id: identifier(NodeId::new, entered.start_node_id, "start_node_id")?,
            parent_scope_instance_id: entered
                .parent_scope_instance_id
                .map(|value| identifier(ScopeInstanceId::new, value, "parent_scope_instance_id"))
                .transpose()?,
            invocation: positive_u64(entered.invocation, "scope_invocation")?,
            occurred_at_epoch_ms,
        },
        wire::event_envelope::Event::ScopeCompleted(completed) => DomainEvent::ScopeCompleted {
            scope_instance_id: identifier(
                ScopeInstanceId::new,
                completed.scope_instance_id,
                "scope_instance_id",
            )?,
            scope_node_id: identifier(NodeId::new, completed.scope_node_id, "scope_node_id")?,
            end_node_id: identifier(NodeId::new, completed.end_node_id, "end_node_id")?,
            occurred_at_epoch_ms,
        },
        wire::event_envelope::Event::WorkflowBranchCompleted(completed) => {
            DomainEvent::WorkflowBranchCompleted {
                end_node_id: identifier(NodeId::new, completed.end_node_id, "end_node_id")?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::WorkflowCompleted(_) => DomainEvent::WorkflowCompleted {
            occurred_at_epoch_ms,
        },
        wire::event_envelope::Event::WorkflowTerminatedForCompliance(terminated) => {
            DomainEvent::WorkflowTerminatedForCompliance {
                policy_id: non_empty(terminated.policy_id, "termination.policy_id")?,
                request_digest: terminated
                    .request_digest
                    .try_into()
                    .map_err(|_| EventCodecError::InvalidDigestLength)?,
                reason_code: non_empty(terminated.reason_code, "termination.reason_code")?,
                reconciliation_count: terminated.reconciliation_count,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::CaseActivated(activated) => DomainEvent::CaseActivated {
            case_id: identifier(CaseId::new, activated.case_id, "case_id")?,
            case_model_id: identifier(CaseModelId::new, activated.case_type, "case_type")?,
            stage_ids: activated
                .stage_ids
                .into_iter()
                .map(|id| identifier(PlanItemId::new, id, "stage_id"))
                .collect::<Result<_, _>>()?,
            milestone_ids: activated
                .milestone_ids
                .into_iter()
                .map(|id| identifier(PlanItemId::new, id, "milestone_id"))
                .collect::<Result<_, _>>()?,
            occurred_at_epoch_ms,
        },
        wire::event_envelope::Event::CaseSentrySatisfied(satisfied) => {
            DomainEvent::CaseSentrySatisfied {
                case_id: identifier(CaseId::new, satisfied.case_id, "case_id")?,
                sentry_id: identifier(SentryId::new, satisfied.sentry_id, "sentry_id")?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::CasePlanItemTransitioned(transitioned) => {
            DomainEvent::CasePlanItemTransitioned {
                case_id: identifier(CaseId::new, transitioned.case_id, "case_id")?,
                plan_item_id: identifier(
                    PlanItemId::new,
                    transitioned.plan_item_id,
                    "plan_item_id",
                )?,
                kind: case_plan_item_kind_from_name(&transitioned.plan_item_kind)?,
                status: case_plan_item_status_from_name(&transitioned.status)?,
                satisfied_sentry_ids: transitioned
                    .satisfied_sentry_ids
                    .into_iter()
                    .map(|id| identifier(SentryId::new, id, "satisfied_sentry_id"))
                    .collect::<Result<_, _>>()?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::CaseCompleted(completed) => DomainEvent::CaseCompleted {
            case_id: identifier(CaseId::new, completed.case_id, "case_id")?,
            occurred_at_epoch_ms,
        },
        wire::event_envelope::Event::UserTaskCancelled(cancelled) => {
            DomainEvent::UserTaskCancelled {
                node_id: identifier(NodeId::new, cancelled.node_id, "node_id")?,
                reason: non_empty(cancelled.reason, "cancellation.reason")?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::WorkflowSuspended(suspended) => {
            DomainEvent::WorkflowSuspended {
                reason: suspended.reason,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::WorkflowResumed(_) => DomainEvent::WorkflowResumed {
            occurred_at_epoch_ms,
        },
        wire::event_envelope::Event::WorkflowCancelled(cancelled) => {
            DomainEvent::WorkflowCancelled {
                reason: cancelled.reason,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::VariablesUpdated(updated) => DomainEvent::VariablesUpdated {
            scope_instance_id: optional_non_empty(updated.scope_instance_id)
                .map(|v| identifier(ScopeInstanceId::new, v, "scope_instance_id"))
                .transpose()?,
            variables: workflow_variables_from_wire(updated.variables)?,
            local: updated.local,
            occurred_at_epoch_ms,
        },
        wire::event_envelope::Event::ScopeCancelled(cancelled) => DomainEvent::ScopeCancelled {
            scope_instance_id: identifier(
                ScopeInstanceId::new,
                cancelled.scope_instance_id,
                "scope_instance_id",
            )?,
            scope_node_id: identifier(NodeId::new, cancelled.scope_node_id, "scope_node_id")?,
            reason: cancelled.reason,
            occurred_at_epoch_ms,
        },
        wire::event_envelope::Event::ChildWorkflowRequested(req) => {
            DomainEvent::ChildWorkflowRequested {
                node_id: identifier(NodeId::new, req.node_id, "node_id")?,
                called_workflow: identifier(WorkflowType::new, req.called_workflow, "called_workflow")?,
                called_version: optional_non_empty(req.called_version)
                    .map(|v| identifier(WorkflowVersion::new, v, "called_version"))
                    .transpose()?,
                child_instance_id: identifier(
                    InstanceId::new,
                    req.child_instance_id,
                    "child_instance_id",
                )?,
                root_instance_id: optional_non_empty(req.root_instance_id)
                    .map(|v| identifier(InstanceId::new, v, "root_instance_id"))
                    .transpose()?,
                input_variables: workflow_variables_from_wire(req.input_variables)?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::ChildWorkflowCompleted(completed) => {
            DomainEvent::ChildWorkflowCompleted {
                node_id: identifier(NodeId::new, completed.node_id, "node_id")?,
                child_instance_id: identifier(
                    InstanceId::new,
                    completed.child_instance_id,
                    "child_instance_id",
                )?,
                outputs: workflow_variables_from_wire(completed.outputs)?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::ChildWorkflowCancelRequested(req) => {
            DomainEvent::ChildWorkflowCancelRequested {
                node_id: identifier(NodeId::new, req.node_id, "node_id")?,
                child_instance_id: identifier(
                    InstanceId::new,
                    req.child_instance_id,
                    "child_instance_id",
                )?,
                reason: req.reason,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::ErrorPropagated(propagated) => DomainEvent::ErrorPropagated {
            origin_node_id: identifier(NodeId::new, propagated.origin_node_id, "origin_node_id")?,
            error_code: non_empty(propagated.error_code, "error_code")?,
            handled_by_boundary_event_id: identifier(
                NodeId::new,
                propagated.handled_by_boundary_event_id,
                "handled_by_boundary_event_id",
            )?,
            occurred_at_epoch_ms,
        },
        wire::event_envelope::Event::SignalBroadcasted(sig) => DomainEvent::SignalBroadcasted {
            origin_node_id: identifier(NodeId::new, sig.origin_node_id, "origin_node_id")?,
            signal_ref: non_empty(sig.signal_ref, "signal_ref")?,
            variables: workflow_variables_from_wire(sig.variables)?,
            occurred_at_epoch_ms,
        },
        wire::event_envelope::Event::EscalationPropagated(esc) => {
            DomainEvent::EscalationPropagated {
                origin_node_id: identifier(NodeId::new, esc.origin_node_id, "origin_node_id")?,
                escalation_code: esc.escalation_code,
                handled_by_node_id: identifier(
                    NodeId::new,
                    esc.handled_by_node_id,
                    "handled_by_node_id",
                )?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::CompensationTriggered(comp) => {
            DomainEvent::CompensationTriggered {
                origin_node_id: identifier(NodeId::new, comp.origin_node_id, "origin_node_id")?,
                activity_id: optional_non_empty(comp.activity_id)
                    .map(|v| identifier(NodeId::new, v, "activity_id"))
                    .transpose()?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::LifecycleListenerTriggered(listener) => {
            DomainEvent::LifecycleListenerTriggered {
                node_id: optional_non_empty(listener.node_id)
                    .map(|v| identifier(NodeId::new, v, "node_id"))
                    .transpose()?,
                event_kind: listener_event_from_name(&listener.event_kind)?,
                listener_ref: non_empty(listener.listener_ref, "listener_ref")?,
                implementation_version: listener.implementation_version,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::ProcessInstanceMigrated(migrated) => {
            DomainEvent::ProcessInstanceMigrated {
                from_workflow_version: identifier(
                    WorkflowVersion::new,
                    migrated.from_workflow_version,
                    "from_workflow_version",
                )?,
                to_workflow_version: identifier(
                    WorkflowVersion::new,
                    migrated.to_workflow_version,
                    "to_workflow_version",
                )?,
                applied_mappings: migrated
                    .applied_mappings
                    .into_iter()
                    .map(|m| {
                        Ok((
                            identifier(NodeId::new, m.from_node_id, "from_node_id")?,
                            identifier(NodeId::new, m.to_node_id, "to_node_id")?,
                        ))
                    })
                    .collect::<Result<_, EventCodecError>>()?,
                additional_variables: workflow_variables_from_wire(migrated.additional_variables)?,
                disarmed_boundary_event_ids: migrated
                    .disarmed_boundary_event_ids
                    .into_iter()
                    .map(|id| identifier(NodeId::new, id, "disarmed_boundary_event_id"))
                    .collect::<Result<_, _>>()?,
                armed_boundary_events: migrated
                    .armed_boundary_events
                    .into_iter()
                    .map(|armed| {
                        Ok(MigratedBoundarySubscription {
                            boundary_event_id: identifier(
                                NodeId::new,
                                armed.boundary_event_id,
                                "boundary_event_id",
                            )?,
                            attached_node_id: identifier(
                                NodeId::new,
                                armed.attached_node_id,
                                "attached_node_id",
                            )?,
                            target_node_id: identifier(
                                NodeId::new,
                                armed.target_node_id,
                                "target_node_id",
                            )?,
                            cancel_activity: armed.cancel_activity,
                            trigger: boundary_trigger_from_wire(
                                armed.trigger_kind,
                                armed.trigger_reference,
                            )?,
                        })
                    })
                    .collect::<Result<_, EventCodecError>>()?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::TransactionCancelled(cancelled) => {
            DomainEvent::TransactionCancelled {
                transaction_node_id: identifier(
                    NodeId::new,
                    cancelled.transaction_node_id,
                    "transaction_node_id",
                )?,
                scope_instance_id: identifier(
                    ScopeInstanceId::new,
                    cancelled.scope_instance_id,
                    "scope_instance_id",
                )?,
                compensated_activity_ids: cancelled
                    .compensated_activity_ids
                    .into_iter()
                    .map(|id| identifier(NodeId::new, id, "compensated_activity_id"))
                    .collect::<Result<_, _>>()?,
                handled_by_boundary_event_id: identifier(
                    NodeId::new,
                    cancelled.handled_by_boundary_event_id,
                    "handled_by_boundary_event_id",
                )?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::AdHocSubProcessEntered(entered) => {
            DomainEvent::AdHocSubProcessEntered {
                node_id: identifier(NodeId::new, entered.node_id, "node_id")?,
                scope_instance_id: identifier(
                    ScopeInstanceId::new,
                    entered.scope_instance_id,
                    "scope_instance_id",
                )?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::AdHocActivityActivated(activated) => {
            DomainEvent::AdHocActivityActivated {
                ad_hoc_node_id: identifier(NodeId::new, activated.ad_hoc_node_id, "ad_hoc_node_id")?,
                scope_instance_id: identifier(
                    ScopeInstanceId::new,
                    activated.scope_instance_id,
                    "scope_instance_id",
                )?,
                activity_node_id: identifier(
                    NodeId::new,
                    activated.activity_node_id,
                    "activity_node_id",
                )?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::AdHocSubProcessCompleted(completed) => {
            DomainEvent::AdHocSubProcessCompleted {
                ad_hoc_node_id: identifier(NodeId::new, completed.ad_hoc_node_id, "ad_hoc_node_id")?,
                scope_instance_id: identifier(
                    ScopeInstanceId::new,
                    completed.scope_instance_id,
                    "scope_instance_id",
                )?,
                cancelled_activity_ids: completed
                    .cancelled_activity_ids
                    .into_iter()
                    .map(|id| identifier(NodeId::new, id, "cancelled_activity_id"))
                    .collect::<Result<_, _>>()?,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::WorkflowInstanceModified(modified) => {
            DomainEvent::WorkflowInstanceModified {
                cancelled_node_ids: modified
                    .cancelled_node_ids
                    .into_iter()
                    .map(|id| identifier(NodeId::new, id, "cancelled_node_id"))
                    .collect::<Result<_, _>>()?,
                activated_node_ids: modified
                    .activated_node_ids
                    .into_iter()
                    .map(|id| identifier(NodeId::new, id, "activated_node_id"))
                    .collect::<Result<_, _>>()?,
                variables: modified
                    .variables
                    .into_iter()
                    .map(workflow_variable_from_wire)
                    .collect::<Result<_, _>>()?,
                reason: modified.reason,
                occurred_at_epoch_ms,
            }
        }
        wire::event_envelope::Event::IncidentRaised(raised) => DomainEvent::IncidentRaised {
            incident_id: non_empty(raised.incident_id, "incident_id")?,
            node_id: identifier(NodeId::new, raised.node_id, "node_id")?,
            kind: incident_kind_from_wire(&raised.kind)?,
            message: raised.message,
            occurred_at_epoch_ms,
        },
        wire::event_envelope::Event::IncidentResolved(resolved) => DomainEvent::IncidentResolved {
            incident_id: non_empty(resolved.incident_id, "incident_id")?,
            resolved_by: non_empty(resolved.resolved_by, "resolved_by")?,
            occurred_at_epoch_ms,
        },
    };
    if let DomainEvent::WorkflowStarted { tenant_id, .. } = &event
        && tenant_id != &metadata_tenant_id
    {
        return Err(EventCodecError::TenantMismatch);
    }
    Ok(EventEnvelope {
        metadata: EventMetadata {
            event_id: metadata.event_id,
            tenant_id: metadata_tenant_id,
            instance_id: identifier(InstanceId::new, metadata.instance_id, "instance_id")?,
            sequence: metadata.sequence,
            schema_version: metadata.schema_version,
            correlation_id: identifier(
                CorrelationId::new,
                metadata.correlation_id,
                "correlation_id",
            )?,
            causation_command_id: identifier(
                CommandId::new,
                metadata.causation_command_id,
                "causation_command_id",
            )?,
            occurred_at_epoch_ms,
            config_version: identifier(
                ConfigVersion::new,
                metadata.config_version,
                "config_version",
            )?,
            policy_version: identifier(
                PolicyVersion::new,
                metadata.policy_version,
                "policy_version",
            )?,
            actor_id: identifier(ActorId::new, metadata.actor_id, "actor_id")?,
            encryption_key_scope: identifier(
                KeyScope::new,
                metadata.encryption_key_scope,
                "encryption_key_scope",
            )?,
            workflow_type: identifier(
                WorkflowType::new,
                metadata.workflow_type,
                "metadata.workflow_type",
            )?,
            workflow_version: identifier(
                WorkflowVersion::new,
                metadata.workflow_version,
                "metadata.workflow_version",
            )?,
            project_id: if metadata.project_id.trim().is_empty() {
                None
            } else {
                Some(identifier(
                    ProjectId::new,
                    metadata.project_id,
                    "metadata.project_id",
                )?)
            },
        },
        event,
    })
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
) -> Result<(String, WorkflowValue), EventCodecError> {
    let name = non_empty(variable.name, "workflow_variable.name")?;
    let value = match variable
        .value
        .ok_or(EventCodecError::MissingWorkflowVariableValue)?
    {
        wire::workflow_variable::Value::NullValue(_) => WorkflowValue::Null,
        wire::workflow_variable::Value::BooleanValue(value) => WorkflowValue::Boolean(value),
        wire::workflow_variable::Value::IntegerValue(value) => WorkflowValue::Integer(value),
        wire::workflow_variable::Value::FloatValue(value) => WorkflowValue::float(value)
            .map_err(|_| EventCodecError::MissingWorkflowVariableValue)?,
        wire::workflow_variable::Value::DecimalValue(value) => WorkflowValue::decimal(value)
            .map_err(|_| EventCodecError::MissingWorkflowVariableValue)?,
        wire::workflow_variable::Value::StringValue(value) => WorkflowValue::String(value),
        wire::workflow_variable::Value::TimestampEpochMs(value) => WorkflowValue::Timestamp(value),
        wire::workflow_variable::Value::ListValue(value) => workflow_value_list_from_wire(value)?,
        wire::workflow_variable::Value::MapValue(map) => {
            WorkflowValue::Map(workflow_variables_from_wire(map.entries)?)
        }
    };
    Ok((name, value))
}

fn workflow_variables_from_wire(
    variables: Vec<wire::WorkflowVariable>,
) -> Result<BTreeMap<String, WorkflowValue>, EventCodecError> {
    let mut result = BTreeMap::new();
    for variable in variables {
        let (name, value) = workflow_variable_from_wire(variable)?;
        if result.insert(name, value).is_some() {
            return Err(EventCodecError::DuplicateWorkflowVariable);
        }
    }
    Ok(result)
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
) -> Result<WorkflowValue, EventCodecError> {
    Ok(WorkflowValue::List(
        list.items
            .into_iter()
            .map(workflow_value_item_from_wire)
            .collect::<Result<_, _>>()?,
    ))
}

fn workflow_value_item_from_wire(
    item: wire::WorkflowValueItem,
) -> Result<WorkflowValue, EventCodecError> {
    use wire::workflow_value_item::Value;
    match item
        .value
        .ok_or(EventCodecError::MissingWorkflowVariableValue)?
    {
        Value::NullValue(_) => Ok(WorkflowValue::Null),
        Value::BooleanValue(value) => Ok(WorkflowValue::Boolean(value)),
        Value::IntegerValue(value) => Ok(WorkflowValue::Integer(value)),
        Value::FloatValue(value) => {
            WorkflowValue::float(value).map_err(|_| EventCodecError::MissingWorkflowVariableValue)
        }
        Value::DecimalValue(value) => {
            WorkflowValue::decimal(value).map_err(|_| EventCodecError::MissingWorkflowVariableValue)
        }
        Value::StringValue(value) => Ok(WorkflowValue::String(value)),
        Value::TimestampEpochMs(value) => Ok(WorkflowValue::Timestamp(value)),
        Value::ListValue(value) => workflow_value_list_from_wire(value),
        Value::MapValue(map) => Ok(WorkflowValue::Map(workflow_variables_from_wire(
            map.entries,
        )?)),
    }
}

const fn multi_instance_mode_to_wire(mode: MultiInstanceMode) -> wire::MultiInstanceMode {
    match mode {
        MultiInstanceMode::Sequential => wire::MultiInstanceMode::Sequential,
        MultiInstanceMode::Parallel => wire::MultiInstanceMode::Parallel,
    }
}

fn multi_instance_mode_from_wire(value: i32) -> Result<MultiInstanceMode, EventCodecError> {
    match wire::MultiInstanceMode::try_from(value) {
        Ok(wire::MultiInstanceMode::Sequential) => Ok(MultiInstanceMode::Sequential),
        Ok(wire::MultiInstanceMode::Parallel) => Ok(MultiInstanceMode::Parallel),
        _ => Err(EventCodecError::InvalidMultiInstanceMode(value)),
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

const fn listener_event_name(kind: bpmp_domain_core::ListenerEvent) -> &'static str {
    use bpmp_domain_core::ListenerEvent;
    match kind {
        ListenerEvent::ProcessStart => "PROCESS_START",
        ListenerEvent::ProcessEnd => "PROCESS_END",
        ListenerEvent::NodeStart => "NODE_START",
        ListenerEvent::NodeEnd => "NODE_END",
        ListenerEvent::TaskCreate => "TASK_CREATE",
        ListenerEvent::TaskComplete => "TASK_COMPLETE",
        ListenerEvent::TaskCancel => "TASK_CANCEL",
    }
}

fn listener_event_from_name(
    value: &str,
) -> Result<bpmp_domain_core::ListenerEvent, EventCodecError> {
    use bpmp_domain_core::ListenerEvent;
    match value {
        "PROCESS_START" => Ok(ListenerEvent::ProcessStart),
        "PROCESS_END" => Ok(ListenerEvent::ProcessEnd),
        "NODE_START" => Ok(ListenerEvent::NodeStart),
        "NODE_END" => Ok(ListenerEvent::NodeEnd),
        "TASK_CREATE" => Ok(ListenerEvent::TaskCreate),
        "TASK_COMPLETE" => Ok(ListenerEvent::TaskComplete),
        "TASK_CANCEL" => Ok(ListenerEvent::TaskCancel),
        _ => Err(EventCodecError::InvalidCaseEnum {
            field: "listener_event_kind",
            value: value.to_owned(),
        }),
    }
}

fn boundary_trigger_from_wire(
    kind: i32,
    reference: String,
) -> Result<BoundaryTrigger, EventCodecError> {
    match wire::BoundaryTriggerKind::try_from(kind) {
        Ok(wire::BoundaryTriggerKind::TimerDate) => Ok(BoundaryTrigger::Timer {
            kind: BoundaryTimerKind::Date,
            expression: non_empty(reference, "boundary_trigger.reference")?,
        }),
        Ok(wire::BoundaryTriggerKind::TimerDuration) => Ok(BoundaryTrigger::Timer {
            kind: BoundaryTimerKind::Duration,
            expression: non_empty(reference, "boundary_trigger.reference")?,
        }),
        Ok(wire::BoundaryTriggerKind::TimerCycle) => Ok(BoundaryTrigger::Timer {
            kind: BoundaryTimerKind::Cycle,
            expression: non_empty(reference, "boundary_trigger.reference")?,
        }),
        Ok(wire::BoundaryTriggerKind::Error) => Ok(BoundaryTrigger::Error {
            error_ref: optional_non_empty(reference),
        }),
        Ok(wire::BoundaryTriggerKind::Message) => Ok(BoundaryTrigger::Message {
            message_ref: non_empty(reference, "boundary_trigger.reference")?,
        }),
        Ok(wire::BoundaryTriggerKind::Signal) => Ok(BoundaryTrigger::Signal {
            signal_ref: non_empty(reference, "boundary_trigger.reference")?,
        }),
        Ok(wire::BoundaryTriggerKind::Escalation) => Ok(BoundaryTrigger::Escalation {
            escalation_ref: optional_non_empty(reference),
        }),
        Ok(wire::BoundaryTriggerKind::Conditional) => Ok(BoundaryTrigger::Conditional {
            expression: non_empty(reference, "boundary_trigger.reference")?,
        }),
        Ok(wire::BoundaryTriggerKind::Cancel) => Ok(BoundaryTrigger::Cancel),
        _ => Err(EventCodecError::InvalidBoundaryTriggerKind(kind)),
    }
}

const fn case_plan_item_kind_name(kind: CasePlanItemKind) -> &'static str {
    match kind {
        CasePlanItemKind::Stage => "STAGE",
        CasePlanItemKind::Milestone => "MILESTONE",
    }
}

fn case_plan_item_kind_from_name(value: &str) -> Result<CasePlanItemKind, EventCodecError> {
    match value {
        "STAGE" => Ok(CasePlanItemKind::Stage),
        "MILESTONE" => Ok(CasePlanItemKind::Milestone),
        _ => Err(EventCodecError::InvalidCaseEnum {
            field: "plan_item_kind",
            value: value.to_owned(),
        }),
    }
}

const fn case_plan_item_status_name(status: CasePlanItemStatus) -> &'static str {
    match status {
        CasePlanItemStatus::Available => "AVAILABLE",
        CasePlanItemStatus::Active => "ACTIVE",
        CasePlanItemStatus::Completed => "COMPLETED",
    }
}

fn case_plan_item_status_from_name(value: &str) -> Result<CasePlanItemStatus, EventCodecError> {
    match value {
        "AVAILABLE" => Ok(CasePlanItemStatus::Available),
        "ACTIVE" => Ok(CasePlanItemStatus::Active),
        "COMPLETED" => Ok(CasePlanItemStatus::Completed),
        _ => Err(EventCodecError::InvalidCaseEnum {
            field: "plan_item_status",
            value: value.to_owned(),
        }),
    }
}

fn optional_non_empty(value: String) -> Option<String> {
    (!value.trim().is_empty()).then_some(value)
}

fn positive(value: u32, field: &'static str) -> Result<u32, EventCodecError> {
    if value == 0 {
        Err(EventCodecError::InvalidPositiveField(field))
    } else {
        Ok(value)
    }
}

fn positive_u64(value: u64, field: &'static str) -> Result<u64, EventCodecError> {
    if value == 0 {
        Err(EventCodecError::InvalidPositiveField(field))
    } else {
        Ok(value)
    }
}

const fn incident_kind_to_wire(kind: IncidentKind) -> &'static str {
    match kind {
        IncidentKind::NoGatewayBranch => "NO_GATEWAY_BRANCH",
        IncidentKind::ExpressionError => "EXPRESSION_ERROR",
        IncidentKind::RetriesExhausted => "RETRIES_EXHAUSTED",
        IncidentKind::WorkerError => "WORKER_ERROR",
    }
}

fn incident_kind_from_wire(value: &str) -> Result<IncidentKind, EventCodecError> {
    match value {
        "NO_GATEWAY_BRANCH" => Ok(IncidentKind::NoGatewayBranch),
        "EXPRESSION_ERROR" => Ok(IncidentKind::ExpressionError),
        "RETRIES_EXHAUSTED" => Ok(IncidentKind::RetriesExhausted),
        "WORKER_ERROR" => Ok(IncidentKind::WorkerError),
        other => Err(EventCodecError::InvalidIncidentKind(other.to_owned())),
    }
}

fn non_empty(value: String, field: &'static str) -> Result<String, EventCodecError> {
    if value.trim().is_empty() {
        Err(EventCodecError::EmptyField(field))
    } else {
        Ok(value)
    }
}

fn identifier<T>(
    constructor: impl FnOnce(String) -> Result<T, IdentifierError>,
    value: String,
    field: &'static str,
) -> Result<T, EventCodecError> {
    constructor(value).map_err(|source| EventCodecError::Identifier { field, source })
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

#[derive(Debug, Error)]
pub enum EventCodecError {
    #[error("event bytes cannot be decoded: {0}")]
    Decode(String),
    #[error("event envelope is missing metadata")]
    MissingMetadata,
    #[error("event envelope is missing its typed event")]
    MissingEvent,
    #[error("workflow started tenant does not match event metadata tenant")]
    TenantMismatch,
    #[error("event field {0} must not be empty")]
    EmptyField(&'static str),
    #[error("workflow variable is missing a typed value")]
    MissingWorkflowVariableValue,
    #[error("workflow event contains a duplicate variable name")]
    DuplicateWorkflowVariable,
    #[error("event contains unknown multi-instance mode {0}")]
    InvalidMultiInstanceMode(i32),
    #[error("event field {0} must be greater than zero")]
    InvalidPositiveField(&'static str),
    #[error("workflow event contains an invalid canonical branch scope")]
    InvalidResourceBranchScope,
    #[error("governance request digest must contain exactly 32 bytes")]
    InvalidDigestLength,
    #[error("event contains unknown boundary trigger kind {0}")]
    InvalidBoundaryTriggerKind(i32),
    #[error("unsupported event schema version {0}")]
    UnsupportedSchema(u32),
    #[error("event field {field} has invalid CMMN enum value {value}")]
    InvalidCaseEnum { field: &'static str, value: String },
    #[error("event contains unknown incident kind {0}")]
    InvalidIncidentKind(String),
    #[error("invalid event identifier in field {field}: {source}")]
    Identifier {
        field: &'static str,
        source: IdentifierError,
    },
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use proptest::prelude::*;

    use super::*;

    #[test]
    fn durable_event_round_trips_with_key_and_configuration_versions() {
        let expected = EventEnvelope {
            metadata: EventMetadata {
                event_id: "event-1".into(),
                tenant_id: TenantId::new("tenant-a").unwrap(),
                instance_id: InstanceId::new("instance-1").unwrap(),
                sequence: 1,
                schema_version: EVENT_SCHEMA_VERSION,
                correlation_id: CorrelationId::new("correlation-1").unwrap(),
                causation_command_id: CommandId::new("command-1").unwrap(),
                occurred_at_epoch_ms: 123,
                config_version: ConfigVersion::new("config-7").unwrap(),
                policy_version: PolicyVersion::new("policy-3").unwrap(),
                actor_id: ActorId::new("actor-1").unwrap(),
                encryption_key_scope: KeyScope::new("tenant-a/operational").unwrap(),
                workflow_type: WorkflowType::new("order").unwrap(),
                workflow_version: WorkflowVersion::new("1").unwrap(),
                project_id: None,
            },
            event: DomainEvent::ServiceTaskActivated {
                node_id: NodeId::new("charge").unwrap(),
                task_type: TaskType::new("payment").unwrap(),
                occurred_at_epoch_ms: 123,
            },
        };

        assert_eq!(
            EventCodec::decode(&EventCodec::encode(&expected)).unwrap(),
            expected
        );
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(100))]

        // Feature: rust-bpm-platform, Property 14: event serialization round-trip
        #[test]
        fn every_generated_typed_event_round_trips(
            suffix in "[a-z][a-z0-9]{0,12}",
            sequence in 1_u64..10_000,
            occurred_at in 1_u64..u64::MAX,
            event_kind in 0_u8..4,
        ) {
            let metadata = EventMetadata {
                event_id: format!("event-{suffix}-{sequence}"),
                tenant_id: TenantId::new("tenant-a").unwrap(),
                instance_id: InstanceId::new(format!("instance-{suffix}")).unwrap(),
                sequence,
                schema_version: EVENT_SCHEMA_VERSION,
                correlation_id: CorrelationId::new(format!("correlation-{suffix}")).unwrap(),
                causation_command_id: CommandId::new(format!("command-{suffix}")).unwrap(),
                occurred_at_epoch_ms: occurred_at,
                config_version: ConfigVersion::new(format!("config-{suffix}")).unwrap(),
                policy_version: PolicyVersion::new(format!("policy-{suffix}")).unwrap(),
                actor_id: ActorId::new(format!("actor-{suffix}")).unwrap(),
                encryption_key_scope: KeyScope::new("tenant-a/operational").unwrap(),
                workflow_type: WorkflowType::new(format!("workflow-{suffix}")).unwrap(),
                workflow_version: WorkflowVersion::new("1").unwrap(),
                project_id: None,
            };
            let node_id = NodeId::new(format!("node-{suffix}")).unwrap();
            let event = match event_kind {
                0 => DomainEvent::ServiceTaskActivated {
                    node_id,
                    task_type: TaskType::new(format!("task-{suffix}")).unwrap(),
                    occurred_at_epoch_ms: occurred_at,
                },
                1 => DomainEvent::UserTaskCompleted {
                    node_id,
                    decision: format!("decision-{suffix}"),
                    form_version_id: String::new(),
                    result_variable: format!("result_{suffix}"),
                    outputs: BTreeMap::new(),
                    occurred_at_epoch_ms: occurred_at,
                },
                2 => DomainEvent::ScriptTaskCompleted {
                    node_id,
                    outputs: BTreeMap::new(),
                    occurred_at_epoch_ms: occurred_at,
                },
                _ => DomainEvent::WorkflowCompleted {
                    occurred_at_epoch_ms: occurred_at,
                },
            };
            let expected = EventEnvelope { metadata, event };
            prop_assert_eq!(
                EventCodec::decode(&EventCodec::encode(&expected)).unwrap(),
                expected,
            );
        }

        // Feature: rust-bpm-platform, Property 39: Historical contracts upcast before deterministic replay
        #[test]
        fn legacy_event_upcast_is_semantically_equivalent(
            suffix in "[a-z][a-z0-9]{0,12}",
            sequence in 1_u64..10_000,
        ) {
            let expected = EventEnvelope {
                metadata: EventMetadata {
                    event_id: format!("event-{suffix}-{sequence}"),
                    tenant_id: TenantId::new("tenant-a").unwrap(),
                    instance_id: InstanceId::new(format!("instance-{suffix}")).unwrap(),
                    sequence,
                    schema_version: EVENT_SCHEMA_VERSION,
                    correlation_id: CorrelationId::new(format!("correlation-{suffix}")).unwrap(),
                    causation_command_id: CommandId::new(format!("command-{suffix}")).unwrap(),
                    occurred_at_epoch_ms: sequence,
                    config_version: ConfigVersion::new("config-1").unwrap(),
                    policy_version: PolicyVersion::new("policy-1").unwrap(),
                    actor_id: ActorId::new("actor-1").unwrap(),
                    encryption_key_scope: KeyScope::new("tenant-a/operational").unwrap(),
                    workflow_type: WorkflowType::new("order").unwrap(),
                    workflow_version: WorkflowVersion::new("1").unwrap(),
                    project_id: None,
                },
                event: DomainEvent::ServiceTaskCompleted {
                    node_id: NodeId::new(format!("node-{suffix}")).unwrap(),
                    outputs: BTreeMap::default(),
                    occurred_at_epoch_ms: sequence,
                },
            };
            let mut legacy = to_wire(&expected);
            legacy.metadata.as_mut().unwrap().schema_version = 0;
            prop_assert_eq!(
                EventCodec::decode(&legacy.encode_to_vec()).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn workflow_started_event_carries_tenant_in_payload_and_metadata() {
        let expected = EventEnvelope {
            metadata: EventMetadata {
                event_id: "event-1".into(),
                tenant_id: TenantId::new("tenant-a").unwrap(),
                instance_id: InstanceId::new("instance-1").unwrap(),
                sequence: 1,
                schema_version: EVENT_SCHEMA_VERSION,
                correlation_id: CorrelationId::new("correlation-1").unwrap(),
                causation_command_id: CommandId::new("command-1").unwrap(),
                occurred_at_epoch_ms: 123,
                config_version: ConfigVersion::new("config-7").unwrap(),
                policy_version: PolicyVersion::new("policy-3").unwrap(),
                actor_id: ActorId::new("actor-1").unwrap(),
                encryption_key_scope: KeyScope::new("tenant-a/operational").unwrap(),
                workflow_type: WorkflowType::new("order").unwrap(),
                workflow_version: WorkflowVersion::new("1").unwrap(),
                project_id: None,
            },
            event: DomainEvent::WorkflowStarted {
                tenant_id: TenantId::new("tenant-a").unwrap(),
                workflow_type: WorkflowType::new("order").unwrap(),
                workflow_version: WorkflowVersion::new("1").unwrap(),
                start_node_id: NodeId::new("start").unwrap(),
                initial_variables: BTreeMap::new(),
                resource_branch_id: None,
                resource_branch_ancestry: Vec::new(),
                organization_version: 0,
                parent_instance_id: None,
                parent_node_id: None,
                root_instance_id: None,
                occurred_at_epoch_ms: 123,
            },
        };

        let encoded = EventCodec::encode(&expected);
        assert_eq!(EventCodec::decode(&encoded).unwrap(), expected);
    }

    #[test]
    fn compliance_termination_event_round_trips_without_pii() {
        let expected = EventEnvelope {
            metadata: EventMetadata {
                event_id: "event-termination".into(),
                tenant_id: TenantId::new("tenant-a").unwrap(),
                instance_id: InstanceId::new("instance-1").unwrap(),
                sequence: 9,
                schema_version: EVENT_SCHEMA_VERSION,
                correlation_id: CorrelationId::new("correlation-1").unwrap(),
                causation_command_id: CommandId::new("command-termination").unwrap(),
                occurred_at_epoch_ms: 123,
                config_version: ConfigVersion::new("config-7").unwrap(),
                policy_version: PolicyVersion::new("policy-3").unwrap(),
                actor_id: ActorId::new("requester-ref").unwrap(),
                encryption_key_scope: KeyScope::new("tenant-a/compliance-audit").unwrap(),
                workflow_type: WorkflowType::new("order").unwrap(),
                workflow_version: WorkflowVersion::new("1").unwrap(),
                project_id: None,
            },
            event: DomainEvent::WorkflowTerminatedForCompliance {
                policy_id: "erasure-policy-7".into(),
                request_digest: [9; 32],
                reason_code: "legal-deadline".into(),
                reconciliation_count: 3,
                occurred_at_epoch_ms: 123,
            },
        };

        assert_eq!(
            EventCodec::decode(&EventCodec::encode(&expected)).unwrap(),
            expected
        );
    }

    #[test]
    fn authoritative_cmmn_event_round_trips() {
        let expected = EventEnvelope {
            metadata: EventMetadata {
                event_id: "event-case-1".into(),
                tenant_id: TenantId::new("tenant-a").unwrap(),
                instance_id: InstanceId::new("instance-1").unwrap(),
                sequence: 3,
                schema_version: EVENT_SCHEMA_VERSION,
                correlation_id: CorrelationId::new("correlation-1").unwrap(),
                causation_command_id: CommandId::new("command-1").unwrap(),
                occurred_at_epoch_ms: 123,
                config_version: ConfigVersion::new("config-7").unwrap(),
                policy_version: PolicyVersion::new("policy-3").unwrap(),
                actor_id: ActorId::new("actor-1").unwrap(),
                encryption_key_scope: KeyScope::new("tenant-a/operational").unwrap(),
                workflow_type: WorkflowType::new("claim-workflow").unwrap(),
                workflow_version: WorkflowVersion::new("1").unwrap(),
                project_id: None,
            },
            event: DomainEvent::CasePlanItemTransitioned {
                case_id: CaseId::new("case-1").unwrap(),
                plan_item_id: PlanItemId::new("assessment").unwrap(),
                kind: CasePlanItemKind::Stage,
                status: CasePlanItemStatus::Active,
                satisfied_sentry_ids: vec![SentryId::new("documents-ready").unwrap()],
                occurred_at_epoch_ms: 123,
            },
        };

        assert_eq!(
            EventCodec::decode(&EventCodec::encode(&expected)).unwrap(),
            expected
        );
    }

    #[test]
    fn user_and_script_task_events_round_trip_typed_execution_contracts() {
        let metadata = EventMetadata {
            event_id: "event-task".into(),
            tenant_id: TenantId::new("tenant-a").unwrap(),
            instance_id: InstanceId::new("instance-1").unwrap(),
            sequence: 2,
            schema_version: EVENT_SCHEMA_VERSION,
            correlation_id: CorrelationId::new("correlation-1").unwrap(),
            causation_command_id: CommandId::new("command-1").unwrap(),
            occurred_at_epoch_ms: 123,
            config_version: ConfigVersion::new("config-7").unwrap(),
            policy_version: PolicyVersion::new("policy-3").unwrap(),
            actor_id: ActorId::new("actor-1").unwrap(),
            encryption_key_scope: KeyScope::new("tenant-a/operational").unwrap(),
            workflow_type: WorkflowType::new("approval").unwrap(),
            workflow_version: WorkflowVersion::new("1").unwrap(),
            project_id: None,
        };
        let events = [
            DomainEvent::UserTaskActivated {
                node_id: NodeId::new("review").unwrap(),
                task_type: TaskType::new("review-request").unwrap(),
                assignment_policy_ref: "approval-reviewers".into(),
                form_key: Some("approval-form-v2".into()),
                occurred_at_epoch_ms: 123,
            },
            DomainEvent::UserTaskCompleted {
                node_id: NodeId::new("review").unwrap(),
                decision: "approved".into(),
                form_version_id: String::new(),
                result_variable: "review_result".into(),
                outputs: BTreeMap::new(),
                occurred_at_epoch_ms: 123,
            },
            DomainEvent::UserTaskCancelled {
                node_id: NodeId::new("review").unwrap(),
                reason: "boundary:review-timeout".into(),
                occurred_at_epoch_ms: 123,
            },
            DomainEvent::ScriptTaskActivated {
                node_id: NodeId::new("calculate").unwrap(),
                task_type: TaskType::new("calculate-risk").unwrap(),
                implementation_ref: "wasm://risk/calculate".into(),
                implementation_version: "sha256:abc123".into(),
                occurred_at_epoch_ms: 123,
            },
            DomainEvent::ScriptTaskCompleted {
                node_id: NodeId::new("calculate").unwrap(),
                outputs: BTreeMap::new(),
                occurred_at_epoch_ms: 123,
            },
        ];

        for event in events {
            let expected = EventEnvelope {
                metadata: metadata.clone(),
                event,
            };
            assert_eq!(
                EventCodec::decode(&EventCodec::encode(&expected)).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn decision_task_evaluated_event_round_trips_outputs() {
        let expected = EventEnvelope {
            metadata: EventMetadata {
                event_id: "event-1".into(),
                tenant_id: TenantId::new("tenant-a").unwrap(),
                instance_id: InstanceId::new("instance-1").unwrap(),
                sequence: 1,
                schema_version: EVENT_SCHEMA_VERSION,
                correlation_id: CorrelationId::new("correlation-1").unwrap(),
                causation_command_id: CommandId::new("command-1").unwrap(),
                occurred_at_epoch_ms: 123,
                config_version: ConfigVersion::new("config-7").unwrap(),
                policy_version: PolicyVersion::new("policy-3").unwrap(),
                actor_id: ActorId::new("actor-1").unwrap(),
                encryption_key_scope: KeyScope::new("tenant-a/operational").unwrap(),
                workflow_type: WorkflowType::new("order").unwrap(),
                workflow_version: WorkflowVersion::new("1").unwrap(),
                project_id: None,
            },
            event: DomainEvent::DecisionTaskEvaluated {
                node_id: NodeId::new("risk").unwrap(),
                decision_table_id: "risk-table".into(),
                outputs: [("approved".into(), WorkflowValue::Boolean(true))].into(),
                occurred_at_epoch_ms: 123,
            },
        };

        let encoded = EventCodec::encode(&expected);
        assert_eq!(EventCodec::decode(&encoded).unwrap(), expected);
    }

    #[test]
    fn gateway_split_event_round_trips_selected_token_obligation() {
        let expected = EventEnvelope {
            metadata: EventMetadata {
                event_id: "event-2".into(),
                tenant_id: TenantId::new("tenant-a").unwrap(),
                instance_id: InstanceId::new("instance-1").unwrap(),
                sequence: 2,
                schema_version: EVENT_SCHEMA_VERSION,
                correlation_id: CorrelationId::new("correlation-1").unwrap(),
                causation_command_id: CommandId::new("command-1").unwrap(),
                occurred_at_epoch_ms: 123,
                config_version: ConfigVersion::new("config-7").unwrap(),
                policy_version: PolicyVersion::new("policy-3").unwrap(),
                actor_id: ActorId::new("actor-1").unwrap(),
                encryption_key_scope: KeyScope::new("tenant-a/operational").unwrap(),
                workflow_type: WorkflowType::new("order").unwrap(),
                workflow_version: WorkflowVersion::new("1").unwrap(),
                project_id: None,
            },
            event: DomainEvent::GatewaySplitActivated {
                gateway_id: NodeId::new("fork").unwrap(),
                join_gateway_id: Some(NodeId::new("join").unwrap()),
                selected_targets: vec![
                    NodeId::new("charge").unwrap(),
                    NodeId::new("reserve").unwrap(),
                ],
                occurred_at_epoch_ms: 123,
            },
        };

        assert_eq!(
            EventCodec::decode(&EventCodec::encode(&expected)).unwrap(),
            expected
        );
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn durable_multi_instance_and_boundary_events_round_trip() {
        let metadata = EventMetadata {
            event_id: "event-runtime".into(),
            tenant_id: TenantId::new("tenant-a").unwrap(),
            instance_id: InstanceId::new("instance-1").unwrap(),
            sequence: 8,
            schema_version: EVENT_SCHEMA_VERSION,
            correlation_id: CorrelationId::new("correlation-1").unwrap(),
            causation_command_id: CommandId::new("command-1").unwrap(),
            occurred_at_epoch_ms: 123,
            config_version: ConfigVersion::new("config-7").unwrap(),
            policy_version: PolicyVersion::new("policy-3").unwrap(),
            actor_id: ActorId::new("actor-1").unwrap(),
            encryption_key_scope: KeyScope::new("tenant-a/operational").unwrap(),
            workflow_type: WorkflowType::new("order").unwrap(),
            workflow_version: WorkflowVersion::new("1").unwrap(),
            project_id: None,
        };
        let node_id = NodeId::new("notify").unwrap();
        let events = vec![
            DomainEvent::BoundaryEventArmed {
                boundary_event_id: NodeId::new("timeout").unwrap(),
                attached_node_id: node_id.clone(),
                target_node_id: NodeId::new("recovery").unwrap(),
                cancel_activity: true,
                trigger: BoundaryTrigger::Timer {
                    kind: BoundaryTimerKind::Duration,
                    expression: "PT5M".into(),
                },
                occurred_at_epoch_ms: 123,
            },
            DomainEvent::BoundaryEventsDisarmed {
                attached_node_id: node_id.clone(),
                boundary_event_ids: vec![NodeId::new("timeout").unwrap()],
                occurred_at_epoch_ms: 123,
            },
            DomainEvent::MultiInstanceStarted {
                node_id: node_id.clone(),
                task_type: TaskType::new("notify-recipient").unwrap(),
                mode: MultiInstanceMode::Parallel,
                total_instances: 3,
                max_parallelism: 2,
                item_variable: Some("recipient".into()),
                items: vec![WorkflowValue::String("a".into())],
                occurred_at_epoch_ms: 123,
            },
            DomainEvent::MultiInstanceIterationActivated {
                node_id: node_id.clone(),
                task_type: TaskType::new("notify-recipient").unwrap(),
                iteration: 0,
                item: Some(WorkflowValue::String("a".into())),
                occurred_at_epoch_ms: 123,
            },
            DomainEvent::MultiInstanceIterationCompleted {
                node_id: node_id.clone(),
                iteration: 0,
                outputs: BTreeMap::new(),
                occurred_at_epoch_ms: 123,
            },
            DomainEvent::MultiInstanceCompleted {
                node_id: node_id.clone(),
                completion_condition_satisfied: true,
                cancelled_iterations: vec![1, 2],
                occurred_at_epoch_ms: 123,
            },
            DomainEvent::BoundaryEventTriggered {
                boundary_event_id: NodeId::new("timeout").unwrap(),
                attached_node_id: node_id,
                target_node_id: NodeId::new("recovery").unwrap(),
                cancel_activity: true,
                cancelled_iterations: vec![1, 2],
                cancelled_task_tokens: 0,
                occurred_at_epoch_ms: 123,
            },
            DomainEvent::WorkflowBranchCompleted {
                end_node_id: NodeId::new("boundary-end").unwrap(),
                occurred_at_epoch_ms: 123,
            },
            DomainEvent::ScopeEntered {
                scope_instance_id: ScopeInstanceId::new("review#1").unwrap(),
                scope_node_id: NodeId::new("review").unwrap(),
                start_node_id: NodeId::new("review-start").unwrap(),
                parent_scope_instance_id: None,
                invocation: 1,
                occurred_at_epoch_ms: 123,
            },
            DomainEvent::ScopeCompleted {
                scope_instance_id: ScopeInstanceId::new("review#1").unwrap(),
                scope_node_id: NodeId::new("review").unwrap(),
                end_node_id: NodeId::new("review-end").unwrap(),
                occurred_at_epoch_ms: 123,
            },
            DomainEvent::WorkflowSuspended {
                reason: "maintenance".into(),
                occurred_at_epoch_ms: 123,
            },
            DomainEvent::WorkflowResumed {
                occurred_at_epoch_ms: 123,
            },
            DomainEvent::WorkflowCancelled {
                reason: "operator-cancel".into(),
                occurred_at_epoch_ms: 123,
            },
            DomainEvent::VariablesUpdated {
                scope_instance_id: Some(ScopeInstanceId::new("review#1").unwrap()),
                local: true,
                variables: [
                    ("null_val".into(), WorkflowValue::Null),
                    ("float_val".into(), WorkflowValue::float(3.5).unwrap()),
                    (
                        "dec_val".into(),
                        WorkflowValue::decimal("19.99".into()).unwrap(),
                    ),
                    ("ts_val".into(), WorkflowValue::Timestamp(1_700_000_000_000)),
                    (
                        "map_val".into(),
                        WorkflowValue::Map(
                            [("nested".into(), WorkflowValue::Integer(42))].into(),
                        ),
                    ),
                ]
                .into(),
                occurred_at_epoch_ms: 123,
            },
            DomainEvent::ScopeCancelled {
                scope_instance_id: ScopeInstanceId::new("review#1").unwrap(),
                scope_node_id: NodeId::new("review").unwrap(),
                reason: "boundary:timeout".into(),
                occurred_at_epoch_ms: 123,
            },
            DomainEvent::ChildWorkflowRequested {
                node_id: NodeId::new("call_sub").unwrap(),
                child_instance_id: InstanceId::new("instance-1-call_sub-1").unwrap(),
                called_workflow: WorkflowType::new("child").unwrap(),
                called_version: Some(WorkflowVersion::new("2").unwrap()),
                input_variables: [("amount".into(), WorkflowValue::Integer(100))].into(),
                root_instance_id: Some(InstanceId::new("instance-1").unwrap()),
                occurred_at_epoch_ms: 123,
            },
            DomainEvent::ChildWorkflowCompleted {
                node_id: NodeId::new("call_sub").unwrap(),
                child_instance_id: InstanceId::new("instance-1-call_sub-1").unwrap(),
                outputs: [("approved".into(), WorkflowValue::Boolean(true))].into(),
                occurred_at_epoch_ms: 123,
            },
            DomainEvent::ChildWorkflowCancelRequested {
                node_id: NodeId::new("call_sub").unwrap(),
                child_instance_id: InstanceId::new("instance-1-call_sub-1").unwrap(),
                reason: "parent-cancelled".into(),
                occurred_at_epoch_ms: 123,
            },
            DomainEvent::ErrorPropagated {
                origin_node_id: NodeId::new("charge").unwrap(),
                error_code: "ERR_DECLINED".into(),
                handled_by_boundary_event_id: NodeId::new("err_catch").unwrap(),
                occurred_at_epoch_ms: 123,
            },
        ];

        for event in events {
            let expected = EventEnvelope {
                metadata: metadata.clone(),
                event,
            };
            assert_eq!(
                EventCodec::decode(&EventCodec::encode(&expected)).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn v1_event_envelope_upcasts_to_current_schema_version() {
        let expected = EventEnvelope {
            metadata: EventMetadata {
                event_id: "event-v1".into(),
                tenant_id: TenantId::new("tenant-a").unwrap(),
                instance_id: InstanceId::new("instance-1").unwrap(),
                sequence: 1,
                schema_version: EVENT_SCHEMA_VERSION,
                correlation_id: CorrelationId::new("correlation-1").unwrap(),
                causation_command_id: CommandId::new("command-1").unwrap(),
                occurred_at_epoch_ms: 123,
                config_version: ConfigVersion::new("config-7").unwrap(),
                policy_version: PolicyVersion::new("policy-3").unwrap(),
                actor_id: ActorId::new("actor-1").unwrap(),
                encryption_key_scope: KeyScope::new("tenant-a/operational").unwrap(),
                workflow_type: WorkflowType::new("order").unwrap(),
                workflow_version: WorkflowVersion::new("1").unwrap(),
                project_id: None,
            },
            event: DomainEvent::ScriptTaskCompleted {
                node_id: NodeId::new("calc").unwrap(),
                outputs: BTreeMap::new(),
                occurred_at_epoch_ms: 123,
            },
        };
        let mut legacy = to_wire(&expected);
        legacy.metadata.as_mut().unwrap().schema_version = 1;
        assert_eq!(
            EventCodec::decode(&legacy.encode_to_vec()).unwrap(),
            expected
        );
    }
}
