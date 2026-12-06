use std::collections::BTreeMap;

use bpmp_contracts::wir::v1::{
    AdHocOrdering as WireAdHocOrdering, CollectOperator as WireCollectOperator,
    ComparisonOperator as WireComparisonOperator, CompilationProfile as WireCompilationProfile,
    EndEventKind as WireEndEventKind, FeelBinaryOperator as WireFeelBinaryOp,
    FeelUnaryOperator as WireFeelUnaryOp, GatewayDirection as WireGatewayDirection,
    HitPolicy as WireHitPolicy, ListenerEvent as WireListenerEvent, TimerKind as WireTimerKind,
    ValueType as WireValueType, WorkflowIntermediateRepresentation, event_trigger, feel_expr,
    feel_literal, guard_expression, node, unary_test, workflow_literal,
};
use bpmp_contracts::{ArtifactError, WirArtifactVerifier, WirCodec};
use bpmp_domain_core::{
    AdHocOrdering, BooleanExpression, BoundaryEventDefinition, BoundaryTimerKind, BoundaryTrigger,
    CaseDefinition, CaseMilestoneDefinition, CaseModelId, CaseSentryDefinition,
    CaseStageDefinition, CollectOperator, ComparisonOperator, CompilationProfile, DecisionInput,
    DecisionOutput, DecisionRule, DecisionTable, DomainError, EndEventKind,
    EventBasedGatewayBranch, ExtensionProperty, ExtensionPropertyValue, FeelBinaryOperator,
    FeelExpr, FeelUnaryOperator, GatewayCoverage, GatewayCoverageDomain, GuardExpression,
    GuardedTransition, HitPolicy, IdentifierError, IntegerInterval, LifecycleListener,
    ListenerEvent, MultiInstanceDefinition, MultiInstanceMode, Node, NodeExecutionMetadata, NodeId,
    PlanItemId, ProjectId, SentryId, StandardLoopDefinition, TaskType, TenantId, ThrowEventTrigger,
    UnaryTest, VariableAggregation, VariableMapping, WorkflowDefinition,
    WorkflowExecutionContracts, WorkflowType, WorkflowValue, WorkflowValueType, WorkflowVersion,
};
use thiserror::Error;

pub struct WirLoader;

impl WirLoader {
    /// Verifies and maps a canonical WIR artifact into validated engine domain data.
    ///
    /// # Errors
    ///
    /// Returns [`WirLoadError`] when integrity/schema validation fails or the
    /// decoded graph cannot construct a valid workflow definition.
    pub fn load(
        artifact: &[u8],
        verifier: &dyn WirArtifactVerifier,
    ) -> Result<WorkflowDefinition, WirLoadError> {
        let wir = WirCodec::open(artifact, verifier)?;
        map_definition(wir)
    }
}

#[allow(clippy::too_many_lines)]
fn map_definition(
    wir: WorkflowIntermediateRepresentation,
) -> Result<WorkflowDefinition, WirLoadError> {
    let tenant_id = TenantId::new(wir.tenant_id).map_err(|source| WirLoadError::Identifier {
        field: "tenant_id",
        source,
    })?;
    let workflow_type =
        WorkflowType::new(wir.workflow_type).map_err(|source| WirLoadError::Identifier {
            field: "workflow_type",
            source,
        })?;
    let workflow_version =
        WorkflowVersion::new(wir.workflow_version).map_err(|source| WirLoadError::Identifier {
            field: "workflow_version",
            source,
        })?;
    let start_node = NodeId::new(wir.start_node_id).map_err(|source| WirLoadError::Identifier {
        field: "start_node_id",
        source,
    })?;
    let mut nodes = Vec::with_capacity(wir.nodes.len());
    let mut boundary_events = Vec::new();
    let mut workflow_properties = map_properties(wir.properties)?;
    if let Some(binding) = wir.resource_scope_binding {
        if binding.branch_id.trim().is_empty() {
            return Err(WirLoadError::EmptyField("resource_scope_binding.branch_id"));
        }
        workflow_properties.push(ExtensionProperty {
            namespace_uri: "urn:bpmp:authorization".into(),
            element_name: "workflow".into(),
            name: "branch-id".into(),
            value: ExtensionPropertyValue::String(binding.branch_id),
        });
    }
    let mut node_metadata = Vec::new();
    let mut conditional_triggers = BTreeMap::new();
    let process_listeners = wir
        .process_listeners
        .into_iter()
        .map(|listener| map_lifecycle_listener(listener, true))
        .collect::<Result<Vec<_>, _>>()?;
    let case_models = wir
        .case_models
        .into_iter()
        .map(map_case_model)
        .collect::<Result<Vec<_>, _>>()?;
    for encoded in wir.nodes {
        let node_id = NodeId::new(encoded.id).map_err(|source| WirLoadError::Identifier {
            field: "node.id",
            source,
        })?;
        for boundary in encoded.boundary_events {
            boundary_events.push(map_boundary_event(
                node_id.clone(),
                boundary,
                &mut conditional_triggers,
            )?);
        }
        let metadata = NodeExecutionMetadata {
            multi_instance: encoded.multi_instance.map(map_multi_instance).transpose()?,
            standard_loop: encoded
                .standard_loop
                .map(|spec| {
                    Ok::<_, WirLoadError>(StandardLoopDefinition {
                        loop_condition: spec.loop_condition.map(map_feel_expr).transpose()?,
                        loop_condition_text: (!spec.loop_condition_text.is_empty())
                            .then_some(spec.loop_condition_text),
                        test_before: spec.test_before,
                        loop_maximum: (spec.loop_maximum > 0).then_some(spec.loop_maximum),
                    })
                })
                .transpose()?,
            compensation_handler_id: if encoded.compensation_handler_id.is_empty() {
                None
            } else {
                Some(node_id_value(
                    encoded.compensation_handler_id,
                    "node.compensation_handler_id",
                )?)
            },
            properties: map_properties(encoded.properties)?,
            owner_scope_id: if encoded.owner_scope_id.is_empty() {
                None
            } else {
                Some(node_id_value(
                    encoded.owner_scope_id,
                    "node.owner_scope_id",
                )?)
            },
            listeners: encoded
                .listeners
                .into_iter()
                .map(|listener| map_lifecycle_listener(listener, false))
                .collect::<Result<Vec<_>, _>>()?,
        };
        if metadata.multi_instance.is_some()
            || metadata.standard_loop.is_some()
            || metadata.compensation_handler_id.is_some()
            || !metadata.properties.is_empty()
            || metadata.owner_scope_id.is_some()
            || !metadata.listeners.is_empty()
        {
            node_metadata.push((node_id.clone(), metadata));
        }
        let kind = match encoded
            .kind
            .ok_or_else(|| WirLoadError::MissingNodeKind(node_id.clone()))?
        {
            node::Kind::Start(start) => Node::Start {
                next: node_id_value(start.next_node_id, "start.next_node_id")?,
            },
            node::Kind::ServiceTask(task) => Node::ServiceTask {
                task_type: TaskType::new(task.task_type).map_err(|source| {
                    WirLoadError::Identifier {
                        field: "service_task.task_type",
                        source,
                    }
                })?,
                next: node_id_value(task.next_node_id, "service_task.next_node_id")?,
            },
            node::Kind::UserTask(task) => Node::UserTask {
                task_type: TaskType::new(task.task_type).map_err(|source| {
                    WirLoadError::Identifier {
                        field: "user_task.task_type",
                        source,
                    }
                })?,
                assignment_policy_ref: non_empty(
                    task.assignment_policy_ref,
                    "user_task.assignment_policy_ref",
                )?,
                form_key: optional_non_empty(task.form_key, "user_task.form_key")?,
                result_variable: non_empty(task.result_variable, "user_task.result_variable")?,
                next: node_id_value(task.next_node_id, "user_task.next_node_id")?,
            },
            node::Kind::ScriptTask(task) => Node::ScriptTask {
                task_type: TaskType::new(task.task_type).map_err(|source| {
                    WirLoadError::Identifier {
                        field: "script_task.task_type",
                        source,
                    }
                })?,
                implementation_ref: non_empty(
                    task.implementation_ref,
                    "script_task.implementation_ref",
                )?,
                implementation_version: non_empty(
                    task.implementation_version,
                    "script_task.implementation_version",
                )?,
                next: node_id_value(task.next_node_id, "script_task.next_node_id")?,
            },
            node::Kind::DecisionTask(task) => Node::DecisionTask {
                decision_table_id: non_empty(
                    task.decision_table_id,
                    "decision_task.decision_table_id",
                )?,
                next: node_id_value(task.next_node_id, "decision_task.next_node_id")?,
            },
            node::Kind::CallActivity(call) => Node::CallActivity {
                called_workflow: WorkflowType::new(call.called_element).map_err(|source| {
                    WirLoadError::Identifier {
                        field: "call_activity.called_element",
                        source,
                    }
                })?,
                called_version: if call.called_version.is_empty() {
                    None
                } else {
                    Some(WorkflowVersion::new(call.called_version).map_err(|source| {
                        WirLoadError::Identifier {
                            field: "call_activity.called_version",
                            source,
                        }
                    })?)
                },
                input_mappings: call
                    .input_mappings
                    .into_iter()
                    .map(map_variable_mapping)
                    .collect::<Result<_, _>>()?,
                output_mappings: call
                    .output_mappings
                    .into_iter()
                    .map(map_variable_mapping)
                    .collect::<Result<_, _>>()?,
                next: node_id_value(call.next_node_id, "call_activity.next_node_id")?,
            },
            node::Kind::SubProcess(scope) => {
                if scope.triggered_by_event {
                    let trigger = map_event_trigger(
                        &node_id,
                        scope.start_trigger.ok_or(WirLoadError::MissingBoundaryTrigger)?,
                        &mut conditional_triggers,
                    )?;
                    Node::EventSubProcess {
                        start: node_id_value(scope.start_node_id, "event_sub.start_node_id")?,
                        end: node_id_value(scope.end_node_id, "event_sub.end_node_id")?,
                        interrupt_parent_scope: scope.interrupt_parent_scope,
                        trigger,
                    }
                } else if scope.is_transaction {
                    Node::Transaction {
                        start: node_id_value(scope.start_node_id, "transaction.start_node_id")?,
                        end: node_id_value(scope.end_node_id, "transaction.end_node_id")?,
                        next: node_id_value(scope.next_node_id, "transaction.next_node_id")?,
                    }
                } else {
                    Node::SubProcess {
                        start: node_id_value(scope.start_node_id, "sub_process.start_node_id")?,
                        end: node_id_value(scope.end_node_id, "sub_process.end_node_id")?,
                        next: node_id_value(scope.next_node_id, "sub_process.next_node_id")?,
                    }
                }
            }
            node::Kind::AdHocSubProcess(adhoc) => {
                let ordering = match WireAdHocOrdering::try_from(adhoc.ordering) {
                    Ok(WireAdHocOrdering::Unspecified | WireAdHocOrdering::Parallel) => {
                        AdHocOrdering::Parallel
                    }
                    Ok(WireAdHocOrdering::Sequential) => AdHocOrdering::Sequential,
                    Err(_) => return Err(WirLoadError::InvalidGatewayDirection(adhoc.ordering)),
                };
                Node::AdHocSubProcess {
                    activities: adhoc
                        .activity_node_ids
                        .into_iter()
                        .map(|id| node_id_value(id, "ad_hoc.activity_node_id"))
                        .collect::<Result<_, _>>()?,
                    next: node_id_value(adhoc.next_node_id, "ad_hoc.next_node_id")?,
                    ordering,
                    cancel_remaining_instances: adhoc.cancel_remaining_instances,
                    completion_condition: adhoc
                        .completion_condition
                        .map(map_feel_expr)
                        .transpose()?,
                    completion_condition_text: (!adhoc.completion_condition_text.is_empty())
                        .then_some(adhoc.completion_condition_text),
                }
            }
            node::Kind::End(end) => {
                let kind = match WireEndEventKind::try_from(end.kind) {
                    Ok(WireEndEventKind::Unspecified) => EndEventKind::None,
                    Ok(WireEndEventKind::Terminate) => EndEventKind::Terminate,
                    Ok(WireEndEventKind::Error) => EndEventKind::Error,
                    Ok(WireEndEventKind::Escalation) => EndEventKind::Escalation,
                    Ok(WireEndEventKind::Compensation) => EndEventKind::Compensation,
                    Ok(WireEndEventKind::Cancel) => EndEventKind::Cancel,
                    Err(_) => return Err(WirLoadError::InvalidGatewayDirection(end.kind)),
                };
                if kind == EndEventKind::None && end.code.is_empty() && !end.terminate_all {
                    Node::End
                } else {
                    Node::TypedEnd {
                        kind,
                        code: (!end.code.is_empty()).then_some(end.code),
                        terminate_all: end.terminate_all,
                    }
                }
            }
            node::Kind::IntermediateCatch(catch) => Node::IntermediateCatchEvent {
                trigger: map_event_trigger(
                    &node_id,
                    catch.trigger.ok_or(WirLoadError::MissingBoundaryTrigger)?,
                    &mut conditional_triggers,
                )?,
                next: node_id_value(catch.next_node_id, "intermediate_catch.next_node_id")?,
            },
            node::Kind::IntermediateThrow(throw) => {
                let trigger = match throw.trigger.and_then(|t| t.trigger) {
                    None => ThrowEventTrigger::None,
                    Some(event_trigger::Trigger::Signal(sig)) => ThrowEventTrigger::Signal {
                        signal_ref: non_empty(sig.signal_ref, "throw.signal_ref")?,
                    },
                    Some(event_trigger::Trigger::Escalation(esc)) => {
                        ThrowEventTrigger::Escalation {
                            escalation_ref: non_empty(esc.escalation_ref, "throw.escalation_ref")?,
                        }
                    }
                    Some(event_trigger::Trigger::Compensation(comp)) => {
                        ThrowEventTrigger::Compensation {
                            activity_id: if comp.activity_ref.is_empty() {
                                None
                            } else {
                                Some(node_id_value(comp.activity_ref, "throw.activity_ref")?)
                            },
                        }
                    }
                    Some(_) => return Err(WirLoadError::MissingBoundaryTrigger),
                };
                Node::IntermediateThrowEvent {
                    trigger,
                    next: node_id_value(throw.next_node_id, "intermediate_throw.next_node_id")?,
                }
            }
            node::Kind::EventBasedGateway(gateway) => Node::EventBasedGateway {
                branches: gateway
                    .branches
                    .into_iter()
                    .map(|branch| {
                        let catch_node_id = node_id_value(
                            branch.catch_node_id,
                            "event_based_gateway.catch_node_id",
                        )?;
                        let trigger = map_event_trigger(
                            &catch_node_id,
                            branch.trigger.ok_or(WirLoadError::MissingBoundaryTrigger)?,
                            &mut conditional_triggers,
                        )?;
                        Ok(EventBasedGatewayBranch {
                            catch_node_id,
                            trigger,
                            target: node_id_value(
                                branch.next_node_id,
                                "event_based_gateway.next_node_id",
                            )?,
                        })
                    })
                    .collect::<Result<Vec<_>, WirLoadError>>()?,
            },
            node::Kind::ReceiveTask(task) => Node::ReceiveTask {
                message_ref: non_empty(task.message_ref, "receive_task.message_ref")?,
                next: node_id_value(task.next_node_id, "receive_task.next_node_id")?,
            },
            node::Kind::ManualTask(task) => Node::ManualTask {
                next: node_id_value(task.next_node_id, "manual_task.next_node_id")?,
            },
            node::Kind::ExclusiveGateway(gateway) => Node::ExclusiveGateway {
                transitions: gateway
                    .transitions
                    .into_iter()
                    .map(map_transition)
                    .collect::<Result<_, _>>()?,
                coverage: gateway.coverage.map(map_coverage).transpose()?,
            },
            node::Kind::ParallelGateway(gateway) => {
                let paired = node_id_value(
                    gateway.paired_gateway_id,
                    "parallel_gateway.paired_gateway_id",
                )?;
                match WireGatewayDirection::try_from(gateway.direction) {
                    Ok(WireGatewayDirection::Split) => Node::ParallelSplit {
                        targets: gateway
                            .target_node_ids
                            .into_iter()
                            .map(|target| node_id_value(target, "parallel_gateway.target_node_ids"))
                            .collect::<Result<_, _>>()?,
                        join: paired,
                    },
                    Ok(WireGatewayDirection::Join) if gateway.target_node_ids.len() == 1 => {
                        Node::ParallelJoin {
                            split: paired,
                            next: node_id_value(
                                gateway.target_node_ids[0].clone(),
                                "parallel_gateway.target_node_ids",
                            )?,
                        }
                    }
                    Ok(WireGatewayDirection::Join) => {
                        return Err(WirLoadError::InvalidGatewayShape(
                            "parallel join must have exactly one target",
                        ));
                    }
                    Ok(WireGatewayDirection::Unspecified) | Err(_) => {
                        return Err(WirLoadError::InvalidGatewayDirection(gateway.direction));
                    }
                }
            }
            node::Kind::InclusiveGateway(gateway) => {
                let paired = if gateway.unstructured_join && gateway.paired_gateway_id.is_empty() {
                    None
                } else {
                    Some(node_id_value(
                        gateway.paired_gateway_id,
                        "inclusive_gateway.paired_gateway_id",
                    )?)
                };
                match WireGatewayDirection::try_from(gateway.direction) {
                    Ok(WireGatewayDirection::Split) => Node::InclusiveSplit {
                        transitions: gateway
                            .transitions
                            .into_iter()
                            .map(map_transition)
                            .collect::<Result<_, _>>()?,
                        coverage: gateway.coverage.map(map_coverage).transpose()?,
                        join: paired,
                    },
                    Ok(WireGatewayDirection::Join)
                        if gateway.transitions.is_empty()
                            && gateway.coverage.is_none()
                            && !gateway.next_node_id.is_empty() =>
                    {
                        Node::InclusiveJoin {
                            split: paired,
                            next: node_id_value(
                                gateway.next_node_id,
                                "inclusive_gateway.next_node_id",
                            )?,
                        }
                    }
                    Ok(WireGatewayDirection::Join) => {
                        return Err(WirLoadError::InvalidGatewayShape(
                            "inclusive join must have one next node and no split transitions",
                        ));
                    }
                    Ok(WireGatewayDirection::Unspecified) | Err(_) => {
                        return Err(WirLoadError::InvalidGatewayDirection(gateway.direction));
                    }
                }
            }
        };
        nodes.push((node_id, kind));
    }
    let compilation_profile = match WireCompilationProfile::try_from(wir.compilation_profile) {
        Ok(WireCompilationProfile::Standard) => CompilationProfile::Standard,
        _ => CompilationProfile::Strict,
    };
    let decision_tables = wir
        .decision_tables
        .into_iter()
        .map(map_decision_table)
        .collect::<Result<Vec<_>, _>>()?;
    let project_id = if wir.project_id.trim().is_empty() {
        None
    } else {
        Some(ProjectId::new(wir.project_id).map_err(|source| WirLoadError::Identifier {
            field: "project_id",
            source,
        })?)
    };
    let mut definition = WorkflowDefinition::new_with_execution_contracts(
        tenant_id,
        workflow_type,
        workflow_version,
        start_node,
        nodes,
        decision_tables,
        WorkflowExecutionContracts {
            boundary_events,
            node_metadata,
            properties: workflow_properties,
            case_models,
            compilation_profile,
            process_listeners,
            conditional_triggers,
        },
    )
    .map_err(WirLoadError::Domain)?;
    if let Some(project_id) = project_id {
        definition = definition.with_project_id(project_id);
    }
    Ok(definition)
}

fn map_case_model(
    model: bpmp_contracts::wir::v1::CaseModel,
) -> Result<CaseDefinition, WirLoadError> {
    Ok(CaseDefinition {
        id: identifier(CaseModelId::new, model.id, "case_model.id")?,
        name: model.name,
        stages: model
            .stages
            .into_iter()
            .map(|stage| {
                Ok(CaseStageDefinition {
                    id: identifier(PlanItemId::new, stage.id, "case_stage.id")?,
                    name: stage.name,
                    entry_sentry_ids: map_sentry_ids(stage.entry_sentry_ids)?,
                    exit_sentry_ids: map_sentry_ids(stage.exit_sentry_ids)?,
                })
            })
            .collect::<Result<_, WirLoadError>>()?,
        milestones: model
            .milestones
            .into_iter()
            .map(|milestone| {
                Ok(CaseMilestoneDefinition {
                    id: identifier(PlanItemId::new, milestone.id, "case_milestone.id")?,
                    name: milestone.name,
                    entry_sentry_ids: map_sentry_ids(milestone.entry_sentry_ids)?,
                })
            })
            .collect::<Result<_, WirLoadError>>()?,
        sentries: model
            .sentries
            .into_iter()
            .map(|sentry| {
                Ok(CaseSentryDefinition {
                    id: identifier(SentryId::new, sentry.id, "case_sentry.id")?,
                    condition: sentry
                        .typed_condition
                        .map(map_boolean_expression)
                        .transpose()?
                        .ok_or(WirLoadError::MissingCaseSentryCondition)?,
                })
            })
            .collect::<Result<_, WirLoadError>>()?,
    })
}

fn map_sentry_ids(ids: Vec<String>) -> Result<Vec<SentryId>, WirLoadError> {
    ids.into_iter()
        .map(|id| identifier(SentryId::new, id, "case_sentry_ref"))
        .collect()
}

fn map_multi_instance(
    spec: bpmp_contracts::wir::v1::MultiInstanceSpec,
) -> Result<MultiInstanceDefinition, WirLoadError> {
    let mode = match bpmp_contracts::wir::v1::MultiInstanceMode::try_from(spec.mode) {
        Ok(bpmp_contracts::wir::v1::MultiInstanceMode::Sequential) => MultiInstanceMode::Sequential,
        Ok(bpmp_contracts::wir::v1::MultiInstanceMode::Parallel) => MultiInstanceMode::Parallel,
        Ok(bpmp_contracts::wir::v1::MultiInstanceMode::Unspecified) | Err(_) => {
            return Err(WirLoadError::InvalidMultiInstanceMode(spec.mode));
        }
    };
    Ok(MultiInstanceDefinition {
        mode,
        collection_expression: (!spec.collection_expression.is_empty())
            .then_some(spec.collection_expression),
        item_variable: (!spec.item_variable.is_empty()).then_some(spec.item_variable),
        cardinality_expression: (!spec.cardinality_expression.is_empty())
            .then_some(spec.cardinality_expression),
        max_parallelism: (spec.max_parallelism > 0).then_some(spec.max_parallelism),
        completion_condition: spec
            .completion_condition
            .map(map_boolean_expression)
            .transpose()?,
        completion_feel_expression: spec
            .completion_feel_expression
            .map(map_feel_expr)
            .transpose()?,
        aggregations: spec
            .aggregations
            .into_iter()
            .map(|agg| {
                Ok(VariableAggregation {
                    target_variable: non_empty(agg.target_variable, "aggregation.target_variable")?,
                    source_variable: (!agg.source_variable.is_empty())
                        .then_some(agg.source_variable),
                    fields: agg
                        .fields
                        .into_iter()
                        .map(map_variable_mapping)
                        .collect::<Result<_, _>>()?,
                })
            })
            .collect::<Result<Vec<_>, WirLoadError>>()?,
    })
}

fn map_lifecycle_listener(
    listener: bpmp_contracts::wir::v1::LifecycleListener,
    is_process_level: bool,
) -> Result<LifecycleListener, WirLoadError> {
    let event = match (WireListenerEvent::try_from(listener.event), is_process_level) {
        (Ok(WireListenerEvent::Start), true) => ListenerEvent::ProcessStart,
        (Ok(WireListenerEvent::End), true) => ListenerEvent::ProcessEnd,
        (Ok(WireListenerEvent::Start), false) => ListenerEvent::NodeStart,
        (Ok(WireListenerEvent::End), false) => ListenerEvent::NodeEnd,
        (Ok(WireListenerEvent::Create), false) => ListenerEvent::TaskCreate,
        (Ok(WireListenerEvent::Complete), false) => ListenerEvent::TaskComplete,
        (Ok(WireListenerEvent::Cancel), false) => ListenerEvent::TaskCancel,
        _ => return Err(WirLoadError::InvalidGatewayDirection(listener.event)),
    };
    Ok(LifecycleListener {
        event,
        implementation_ref: non_empty(listener.listener_ref, "listener.listener_ref")?,
        implementation_version: listener.implementation_version,
    })
}

fn map_properties(
    properties: Vec<bpmp_contracts::wir::v1::ExtensionProperty>,
) -> Result<Vec<ExtensionProperty>, WirLoadError> {
    properties
        .into_iter()
        .map(|property| {
            let value = match property
                .value
                .and_then(|property| property.value)
                .ok_or(WirLoadError::MissingPropertyValue)?
            {
                bpmp_contracts::wir::v1::property_value::Value::StringValue(value) => {
                    ExtensionPropertyValue::String(value)
                }
                bpmp_contracts::wir::v1::property_value::Value::IntegerValue(value) => {
                    ExtensionPropertyValue::Integer(value)
                }
                bpmp_contracts::wir::v1::property_value::Value::BooleanValue(value) => {
                    ExtensionPropertyValue::Boolean(value)
                }
                bpmp_contracts::wir::v1::property_value::Value::DurationMilliseconds(value) => {
                    ExtensionPropertyValue::DurationMilliseconds(value)
                }
            };
            Ok(ExtensionProperty {
                namespace_uri: non_empty(property.namespace_uri, "property.namespace_uri")?,
                element_name: non_empty(property.element_name, "property.element_name")?,
                name: non_empty(property.name, "property.name")?,
                value,
            })
        })
        .collect()
}

fn map_event_trigger(
    subscription_id: &NodeId,
    event_trigger: bpmp_contracts::wir::v1::EventTrigger,
    conditional_triggers: &mut BTreeMap<NodeId, FeelExpr>,
) -> Result<BoundaryTrigger, WirLoadError> {
    let trigger = event_trigger
        .trigger
        .ok_or(WirLoadError::MissingBoundaryTrigger)?;
    match trigger {
        event_trigger::Trigger::Timer(timer) => {
            let kind = match WireTimerKind::try_from(timer.kind) {
                Ok(WireTimerKind::Date) => BoundaryTimerKind::Date,
                Ok(WireTimerKind::Duration) => BoundaryTimerKind::Duration,
                Ok(WireTimerKind::Cycle) => BoundaryTimerKind::Cycle,
                Ok(WireTimerKind::Unspecified) | Err(_) => {
                    return Err(WirLoadError::InvalidTimerKind(timer.kind));
                }
            };
            Ok(BoundaryTrigger::Timer {
                kind,
                expression: non_empty(timer.expression, "boundary.timer.expression")?,
            })
        }
        event_trigger::Trigger::Error(error) => Ok(BoundaryTrigger::Error {
            error_ref: (!error.error_ref.is_empty()).then_some(error.error_ref),
        }),
        event_trigger::Trigger::Message(message) => Ok(BoundaryTrigger::Message {
            message_ref: non_empty(message.message_ref, "boundary.message_ref")?,
        }),
        event_trigger::Trigger::Signal(signal) => Ok(BoundaryTrigger::Signal {
            signal_ref: non_empty(signal.signal_ref, "boundary.signal_ref")?,
        }),
        event_trigger::Trigger::Escalation(escalation) => Ok(BoundaryTrigger::Escalation {
            escalation_ref: (!escalation.escalation_ref.is_empty())
                .then_some(escalation.escalation_ref),
        }),
        event_trigger::Trigger::Conditional(cond) => {
            let feel = map_feel_expr(
                cond.condition
                    .ok_or(WirLoadError::MissingBoundaryTrigger)?,
            )?;
            let expression = non_empty(cond.expression_text, "conditional.expression_text")?;
            conditional_triggers.insert(subscription_id.clone(), feel);
            Ok(BoundaryTrigger::Conditional { expression })
        }
        event_trigger::Trigger::Compensation(_) => Err(WirLoadError::MissingBoundaryTrigger),
        event_trigger::Trigger::Cancel(_) => Ok(BoundaryTrigger::Cancel),
    }
}

fn map_boundary_event(
    owner: NodeId,
    boundary: bpmp_contracts::wir::v1::BoundaryEvent,
    conditional_triggers: &mut BTreeMap<NodeId, FeelExpr>,
) -> Result<(NodeId, BoundaryEventDefinition), WirLoadError> {
    let id = node_id_value(boundary.id, "boundary.id")?;
    let trigger = map_event_trigger(
        &id,
        boundary.trigger.ok_or(WirLoadError::MissingBoundaryTrigger)?,
        conditional_triggers,
    )?;
    Ok((
        owner,
        BoundaryEventDefinition {
            id,
            cancel_activity: boundary.cancel_activity,
            target: node_id_value(boundary.target_node_id, "boundary.target_node_id")?,
            trigger,
        },
    ))
}

fn map_decision_table(
    table: bpmp_contracts::wir::v1::DecisionTable,
) -> Result<DecisionTable, WirLoadError> {
    let hit_policy = match WireHitPolicy::try_from(table.hit_policy) {
        Ok(WireHitPolicy::Unique) => HitPolicy::Unique,
        Ok(WireHitPolicy::First) => HitPolicy::First,
        Ok(WireHitPolicy::Collect) => {
            let operator = match WireCollectOperator::try_from(table.collect_operator) {
                Ok(WireCollectOperator::Unspecified | WireCollectOperator::List) => {
                    CollectOperator::List
                }
                Ok(WireCollectOperator::Sum) => CollectOperator::Sum,
                Ok(WireCollectOperator::Min) => CollectOperator::Min,
                Ok(WireCollectOperator::Max) => CollectOperator::Max,
                Ok(WireCollectOperator::Count) => CollectOperator::Count,
                Err(_) => return Err(WirLoadError::InvalidHitPolicy(table.collect_operator)),
            };
            HitPolicy::Collect(operator)
        }
        Ok(WireHitPolicy::Unspecified) | Err(_) => {
            return Err(WirLoadError::InvalidHitPolicy(table.hit_policy));
        }
    };
    Ok(DecisionTable {
        id: non_empty(table.id, "decision_table.id")?,
        hit_policy,
        inputs: table
            .inputs
            .into_iter()
            .map(|input| {
                Ok(DecisionInput {
                    name: non_empty(input.name, "decision_input.name")?,
                    value_type: map_value_type(input.value_type)?,
                })
            })
            .collect::<Result<_, WirLoadError>>()?,
        outputs: table
            .outputs
            .into_iter()
            .map(|output| {
                Ok(DecisionOutput {
                    name: non_empty(output.name, "decision_output.name")?,
                    value_type: map_value_type(output.value_type)?,
                })
            })
            .collect::<Result<_, WirLoadError>>()?,
        rules: table
            .rules
            .into_iter()
            .map(map_decision_rule)
            .collect::<Result<_, _>>()?,
    })
}

fn map_decision_rule(
    rule: bpmp_contracts::wir::v1::DecisionRule,
) -> Result<DecisionRule, WirLoadError> {
    Ok(DecisionRule {
        id: non_empty(rule.id, "decision_rule.id")?,
        input_tests: rule
            .input_tests
            .into_iter()
            .map(map_unary_test)
            .collect::<Result<_, _>>()?,
        output_values: rule
            .output_values
            .into_iter()
            .map(map_workflow_literal)
            .collect::<Result<_, _>>()?,
    })
}

fn map_unary_test(test: bpmp_contracts::wir::v1::UnaryTest) -> Result<UnaryTest, WirLoadError> {
    match test.test.ok_or(WirLoadError::MissingUnaryTest)? {
        unary_test::Test::Any(_) => Ok(UnaryTest::Any),
        unary_test::Test::Equal(value) => Ok(UnaryTest::Equal(map_workflow_literal(value)?)),
        unary_test::Test::IntegerInterval(interval) => {
            Ok(UnaryTest::IntegerInterval(map_integer_interval(interval)))
        }
    }
}

fn map_workflow_literal(
    value: bpmp_contracts::wir::v1::WorkflowLiteral,
) -> Result<WorkflowValue, WirLoadError> {
    match value.value.ok_or(WirLoadError::MissingWorkflowLiteral)? {
        workflow_literal::Value::BooleanValue(value) => Ok(WorkflowValue::Boolean(value)),
        workflow_literal::Value::IntegerValue(value) => Ok(WorkflowValue::Integer(value)),
        workflow_literal::Value::StringValue(value) => Ok(WorkflowValue::String(value)),
    }
}

fn map_coverage(
    coverage: bpmp_contracts::wir::v1::GatewayCoverage,
) -> Result<GatewayCoverage, WirLoadError> {
    if coverage.solver_verified {
        if !coverage.variable.is_empty()
            || coverage.value_type != 0
            || !coverage.enum_values.is_empty()
            || !coverage.integer_intervals.is_empty()
        {
            return Err(WirLoadError::InvalidCoverage(
                "symbolic coverage must not include a simple domain proof",
            ));
        }
        return Ok(GatewayCoverage {
            variable: String::new(),
            domain: GatewayCoverageDomain::Symbolic,
        });
    }
    if coverage.variable.trim().is_empty() {
        return Err(WirLoadError::EmptyCoverageVariable);
    }
    let domain = match WireValueType::try_from(coverage.value_type) {
        Ok(WireValueType::Boolean) => {
            if !coverage.enum_values.is_empty() || !coverage.integer_intervals.is_empty() {
                return Err(WirLoadError::InvalidCoverage(
                    "boolean coverage must not include enum values or integer intervals",
                ));
            }
            GatewayCoverageDomain::Boolean
        }
        Ok(WireValueType::String) => {
            if coverage.enum_values.is_empty() || !coverage.integer_intervals.is_empty() {
                return Err(WirLoadError::InvalidCoverage(
                    "string enum coverage requires enum values and no integer intervals",
                ));
            }
            GatewayCoverageDomain::Enum {
                values: coverage.enum_values,
            }
        }
        Ok(WireValueType::Integer) => {
            if !coverage.enum_values.is_empty() || coverage.integer_intervals.is_empty() {
                return Err(WirLoadError::InvalidCoverage(
                    "integer coverage requires intervals and no enum values",
                ));
            }
            GatewayCoverageDomain::Integer {
                intervals: coverage
                    .integer_intervals
                    .into_iter()
                    .map(map_integer_interval)
                    .collect(),
            }
        }
        Ok(WireValueType::Unspecified) | Err(_) => {
            return Err(WirLoadError::InvalidCoverageValueType(coverage.value_type));
        }
    };
    Ok(GatewayCoverage {
        variable: coverage.variable,
        domain,
    })
}

fn map_transition(
    transition: bpmp_contracts::wir::v1::ConditionalTransition,
) -> Result<GuardedTransition, WirLoadError> {
    let target = node_id_value(transition.target_node_id, "gateway.target_node_id")?;
    let (guard, expression, feel_expression) = if transition.is_default {
        if transition.guard.is_some()
            || transition.expression.is_some()
            || transition.feel_expression.is_some()
        {
            return Err(WirLoadError::DefaultTransitionHasGuard(target));
        }
        (None, None, None)
    } else {
        match (
            transition.guard,
            transition.expression,
            transition.feel_expression,
        ) {
            (Some(guard), None, None) => (Some(map_guard(guard)?), None, None),
            (None, Some(expression), None) => {
                (None, Some(map_boolean_expression(expression)?), None)
            }
            (None, None, Some(feel)) => (None, None, Some(map_feel_expr(feel)?)),
            (None, None, None) => return Err(WirLoadError::MissingTransitionGuard(target)),
            _ => {
                return Err(WirLoadError::ConflictingGuardRepresentations(target));
            }
        }
    };
    Ok(GuardedTransition {
        target,
        guard,
        expression,
        feel_expression,
    })
}

fn map_variable_mapping(
    mapping: bpmp_contracts::wir::v1::VariableMapping,
) -> Result<VariableMapping, WirLoadError> {
    Ok(VariableMapping {
        target_variable: non_empty(mapping.target_variable, "variable_mapping.target_variable")?,
        source_expr: map_feel_expr(
            mapping
                .source_expr
                .ok_or(WirLoadError::MissingBooleanExpression)?,
        )?,
    })
}

#[allow(clippy::too_many_lines)]
fn map_feel_expr(expr: bpmp_contracts::wir::v1::FeelExpr) -> Result<FeelExpr, WirLoadError> {
    match expr.expr.ok_or(WirLoadError::MissingBooleanExpression)? {
        feel_expr::Expr::Literal(lit) => {
            let value = match lit.value.ok_or(WirLoadError::MissingWorkflowLiteral)? {
                feel_literal::Value::NullValue(_) => WorkflowValue::Null,
                feel_literal::Value::BooleanValue(v) => WorkflowValue::Boolean(v),
                feel_literal::Value::IntegerValue(v) => WorkflowValue::Integer(v),
                feel_literal::Value::FloatValue(v) => {
                    WorkflowValue::float(v).map_err(WirLoadError::Domain)?
                }
                feel_literal::Value::DecimalValue(v) => {
                    WorkflowValue::decimal(v).map_err(WirLoadError::Domain)?
                }
                feel_literal::Value::StringValue(v) => WorkflowValue::String(v),
                feel_literal::Value::TimestampEpochMs(v) => WorkflowValue::Timestamp(v),
            };
            Ok(FeelExpr::Literal(value))
        }
        feel_expr::Expr::PathRef(path) => {
            if path.segments.is_empty() {
                return Err(WirLoadError::EmptyField("feel_path_ref.segments"));
            }
            Ok(FeelExpr::PathRef(path.segments))
        }
        feel_expr::Expr::Unary(unary) => {
            let operator = match WireFeelUnaryOp::try_from(unary.operator) {
                Ok(WireFeelUnaryOp::Not) => FeelUnaryOperator::Not,
                Ok(WireFeelUnaryOp::Negate) => FeelUnaryOperator::Negate,
                _ => return Err(WirLoadError::MissingBooleanExpression),
            };
            let operand = map_feel_expr(
                *unary
                    .operand
                    .ok_or(WirLoadError::MissingBooleanExpression)?,
            )?;
            Ok(FeelExpr::Unary {
                operator,
                operand: Box::new(operand),
            })
        }
        feel_expr::Expr::Binary(binary) => {
            let operator = match WireFeelBinaryOp::try_from(binary.operator) {
                Ok(WireFeelBinaryOp::Add) => FeelBinaryOperator::Add,
                Ok(WireFeelBinaryOp::Sub) => FeelBinaryOperator::Sub,
                Ok(WireFeelBinaryOp::Mul) => FeelBinaryOperator::Mul,
                Ok(WireFeelBinaryOp::Div) => FeelBinaryOperator::Div,
                Ok(WireFeelBinaryOp::Mod) => FeelBinaryOperator::Mod,
                Ok(WireFeelBinaryOp::Eq) => FeelBinaryOperator::Eq,
                Ok(WireFeelBinaryOp::Neq) => FeelBinaryOperator::Neq,
                Ok(WireFeelBinaryOp::Lt) => FeelBinaryOperator::Lt,
                Ok(WireFeelBinaryOp::Lte) => FeelBinaryOperator::Lte,
                Ok(WireFeelBinaryOp::Gt) => FeelBinaryOperator::Gt,
                Ok(WireFeelBinaryOp::Gte) => FeelBinaryOperator::Gte,
                Ok(WireFeelBinaryOp::And) => FeelBinaryOperator::And,
                Ok(WireFeelBinaryOp::Or) => FeelBinaryOperator::Or,
                Ok(WireFeelBinaryOp::In) => FeelBinaryOperator::In,
                _ => return Err(WirLoadError::MissingBooleanExpression),
            };
            let left = map_feel_expr(*binary.left.ok_or(WirLoadError::MissingBooleanExpression)?)?;
            let right =
                map_feel_expr(*binary.right.ok_or(WirLoadError::MissingBooleanExpression)?)?;
            Ok(FeelExpr::Binary {
                operator,
                left: Box::new(left),
                right: Box::new(right),
            })
        }
        feel_expr::Expr::Conditional(cond) => Ok(FeelExpr::Conditional {
            condition: Box::new(map_feel_expr(
                *cond
                    .condition
                    .ok_or(WirLoadError::MissingBooleanExpression)?,
            )?),
            then_branch: Box::new(map_feel_expr(
                *cond
                    .then_branch
                    .ok_or(WirLoadError::MissingBooleanExpression)?,
            )?),
            else_branch: Box::new(map_feel_expr(
                *cond
                    .else_branch
                    .ok_or(WirLoadError::MissingBooleanExpression)?,
            )?),
        }),
        feel_expr::Expr::FunctionCall(call) => Ok(FeelExpr::FunctionCall {
            name: non_empty(call.name, "feel_function_call.name")?,
            arguments: call
                .arguments
                .into_iter()
                .map(map_feel_expr)
                .collect::<Result<_, _>>()?,
        }),
        feel_expr::Expr::List(list) => Ok(FeelExpr::List(
            list.items
                .into_iter()
                .map(map_feel_expr)
                .collect::<Result<_, _>>()?,
        )),
        feel_expr::Expr::Map(map) => Ok(FeelExpr::Map(
            map.entries
                .into_iter()
                .map(|entry| {
                    Ok((
                        non_empty(entry.key, "feel_map_entry.key")?,
                        map_feel_expr(
                            entry
                                .value
                                .ok_or(WirLoadError::MissingBooleanExpression)?,
                        )?,
                    ))
                })
                .collect::<Result<_, WirLoadError>>()?,
        )),
        feel_expr::Expr::InRange(range) => Ok(FeelExpr::InRange {
            target: Box::new(map_feel_expr(
                *range.target.ok_or(WirLoadError::MissingBooleanExpression)?,
            )?),
            lower: Box::new(map_feel_expr(
                *range.lower.ok_or(WirLoadError::MissingBooleanExpression)?,
            )?),
            upper: Box::new(map_feel_expr(
                *range.upper.ok_or(WirLoadError::MissingBooleanExpression)?,
            )?),
            lower_inclusive: range.lower_inclusive,
            upper_inclusive: range.upper_inclusive,
        }),
    }
}

fn map_boolean_expression(
    expression: bpmp_contracts::wir::v1::BooleanExpression,
) -> Result<BooleanExpression, WirLoadError> {
    use bpmp_contracts::wir::v1::boolean_expression::Expression;
    match expression
        .expression
        .ok_or(WirLoadError::MissingBooleanExpression)?
    {
        Expression::Comparison(guard) => Ok(BooleanExpression::Comparison(map_guard(guard)?)),
        Expression::Conjunction(junction) => {
            if junction.operands.len() < 2 {
                return Err(WirLoadError::InvalidBooleanJunction);
            }
            Ok(BooleanExpression::Conjunction(
                junction
                    .operands
                    .into_iter()
                    .map(map_boolean_expression)
                    .collect::<Result<_, _>>()?,
            ))
        }
        Expression::Disjunction(junction) => {
            if junction.operands.len() < 2 {
                return Err(WirLoadError::InvalidBooleanJunction);
            }
            Ok(BooleanExpression::Disjunction(
                junction
                    .operands
                    .into_iter()
                    .map(map_boolean_expression)
                    .collect::<Result<_, _>>()?,
            ))
        }
        Expression::Negation(operand) => Ok(BooleanExpression::Negation(Box::new(
            map_boolean_expression(*operand)?,
        ))),
        Expression::Constant(value) => Ok(BooleanExpression::Constant(value)),
    }
}

fn map_guard(
    guard: bpmp_contracts::wir::v1::GuardExpression,
) -> Result<GuardExpression, WirLoadError> {
    let operator = match WireComparisonOperator::try_from(guard.operator) {
        Ok(WireComparisonOperator::Equal) => ComparisonOperator::Equal,
        Ok(WireComparisonOperator::NotEqual) => ComparisonOperator::NotEqual,
        Ok(WireComparisonOperator::LessThan) => ComparisonOperator::LessThan,
        Ok(WireComparisonOperator::LessThanOrEqual) => ComparisonOperator::LessThanOrEqual,
        Ok(WireComparisonOperator::GreaterThan) => ComparisonOperator::GreaterThan,
        Ok(WireComparisonOperator::GreaterThanOrEqual) => ComparisonOperator::GreaterThanOrEqual,
        Ok(WireComparisonOperator::Unspecified) | Err(_) => {
            return Err(WirLoadError::InvalidComparisonOperator(guard.operator));
        }
    };
    let literal = match guard.literal.ok_or(WirLoadError::MissingGuardLiteral)? {
        guard_expression::Literal::BooleanValue(value) => WorkflowValue::Boolean(value),
        guard_expression::Literal::IntegerValue(value) => WorkflowValue::Integer(value),
        guard_expression::Literal::StringValue(value) => WorkflowValue::String(value),
    };
    if guard.variable.trim().is_empty() {
        return Err(WirLoadError::EmptyGuardVariable);
    }
    Ok(GuardExpression {
        variable: guard.variable,
        operator,
        literal,
    })
}

fn node_id_value(value: String, field: &'static str) -> Result<NodeId, WirLoadError> {
    NodeId::new(value).map_err(|source| WirLoadError::Identifier { field, source })
}

fn identifier<T>(
    constructor: impl FnOnce(String) -> Result<T, IdentifierError>,
    value: String,
    field: &'static str,
) -> Result<T, WirLoadError> {
    constructor(value).map_err(|source| WirLoadError::Identifier { field, source })
}

fn map_value_type(value_type: i32) -> Result<WorkflowValueType, WirLoadError> {
    match WireValueType::try_from(value_type) {
        Ok(WireValueType::Boolean) => Ok(WorkflowValueType::Boolean),
        Ok(WireValueType::Integer) => Ok(WorkflowValueType::Integer),
        Ok(WireValueType::String) => Ok(WorkflowValueType::String),
        Ok(WireValueType::Unspecified) | Err(_) => Err(WirLoadError::InvalidValueType(value_type)),
    }
}

fn map_integer_interval(interval: bpmp_contracts::wir::v1::IntegerInterval) -> IntegerInterval {
    IntegerInterval {
        lower: (!interval.lower_unbounded).then_some(interval.lower_bound),
        upper: (!interval.upper_unbounded).then_some(interval.upper_bound),
    }
}

fn non_empty(value: String, field: &'static str) -> Result<String, WirLoadError> {
    if value.trim().is_empty() {
        Err(WirLoadError::EmptyField(field))
    } else {
        Ok(value)
    }
}

fn optional_non_empty(value: String, field: &'static str) -> Result<Option<String>, WirLoadError> {
    if value.is_empty() {
        Ok(None)
    } else {
        non_empty(value, field).map(Some)
    }
}

#[derive(Debug, Error)]
pub enum WirLoadError {
    #[error(transparent)]
    Artifact(#[from] ArtifactError),
    #[error("invalid identifier in WIR field {field}: {source}")]
    Identifier {
        field: &'static str,
        source: IdentifierError,
    },
    #[error("WIR node {0} has no kind")]
    MissingNodeKind(NodeId),
    #[error("default gateway transition to {0} must not contain a guard")]
    DefaultTransitionHasGuard(NodeId),
    #[error("non-default gateway transition to {0} is missing a guard")]
    MissingTransitionGuard(NodeId),
    #[error("gateway transition to {0} contains both guard representations")]
    ConflictingGuardRepresentations(NodeId),
    #[error("gateway boolean expression has no expression")]
    MissingBooleanExpression,
    #[error("CMMN sentry is missing its compiled typed condition")]
    MissingCaseSentryCondition,
    #[error("gateway boolean junction must contain at least two operands")]
    InvalidBooleanJunction,
    #[error("gateway guard has unsupported comparison operator tag {0}")]
    InvalidComparisonOperator(i32),
    #[error("gateway guard has no literal")]
    MissingGuardLiteral,
    #[error("gateway guard variable is empty")]
    EmptyGuardVariable,
    #[error("gateway coverage variable is empty")]
    EmptyCoverageVariable,
    #[error("gateway coverage has unsupported value type tag {0}")]
    InvalidCoverageValueType(i32),
    #[error("gateway coverage is invalid: {0}")]
    InvalidCoverage(&'static str),
    #[error("gateway direction tag {0} is invalid")]
    InvalidGatewayDirection(i32),
    #[error("gateway shape is invalid: {0}")]
    InvalidGatewayShape(&'static str),
    #[error("decision table hit policy tag {0} is invalid")]
    InvalidHitPolicy(i32),
    #[error("decision table hit policy {0} is not supported by this engine phase")]
    UnsupportedHitPolicy(&'static str),
    #[error("WIR value type tag {0} is invalid")]
    InvalidValueType(i32),
    #[error("WIR field {0} must not be empty")]
    EmptyField(&'static str),
    #[error("decision unary test has no typed test")]
    MissingUnaryTest,
    #[error("decision literal has no typed value")]
    MissingWorkflowLiteral,
    #[error("boundary event has no trigger")]
    MissingBoundaryTrigger,
    #[error("boundary timer kind tag {0} is invalid")]
    InvalidTimerKind(i32),
    #[error("multi-instance mode tag {0} is invalid")]
    InvalidMultiInstanceMode(i32),
    #[error("extension property has no typed value")]
    MissingPropertyValue,
    #[error(transparent)]
    Domain(DomainError),
}
