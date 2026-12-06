use std::collections::{BTreeMap, BTreeSet};

use proptest::prelude::*;

use super::*;
use crate::{
    BoundaryRuntimePolicy, CaseId, CaseModelId, ConfigId, ConfigVersion, ConfigurationScope,
    EnginePolicy, EngineWorkerPolicy, FeelExpr, KeyScope, LocalWasmPolicy, NodeId, PlanItemId,
    PolicyVersion, RemoteWorkerPolicy, ResolvedConfigSnapshot, RetryPolicy, ScopeKind, SentryId,
    TaskType, TenantId, VariableLookup, VariableMapping, WorkflowType, WorkflowVersion,
    eval_feel_bool,
};

fn id<T>(
    constructor: impl FnOnce(String) -> Result<T, crate::identifiers::IdentifierError>,
    value: &str,
) -> T {
    constructor(value.to_owned()).expect("test identifier must be valid")
}

fn definition() -> WorkflowDefinition {
    let start = id(NodeId::new, "start");
    let task = id(NodeId::new, "task");
    let end = id(NodeId::new, "end");
    WorkflowDefinition::new(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "order"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        [
            (start, Node::Start { next: task.clone() }),
            (
                task,
                Node::ServiceTask {
                    task_type: id(TaskType::new, "charge"),
                    next: end.clone(),
                },
            ),
            (end, Node::End),
        ],
    )
    .expect("test workflow must be valid")
}

fn gateway_definition() -> WorkflowDefinition {
    let start = id(NodeId::new, "start");
    let gateway = id(NodeId::new, "route");
    let approved = id(NodeId::new, "approved");
    let rejected = id(NodeId::new, "rejected");
    WorkflowDefinition::new(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "routing"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        [
            (
                start,
                Node::Start {
                    next: gateway.clone(),
                },
            ),
            (
                gateway,
                Node::ExclusiveGateway {
                    transitions: vec![
                        GuardedTransition {
                            target: approved.clone(),
                            guard: Some(GuardExpression {
                                variable: "approved".into(),
                                operator: ComparisonOperator::Equal,
                                literal: WorkflowValue::Boolean(true),
                            }),
                            expression: None,
                            feel_expression: None,
                        },
                        GuardedTransition {
                            target: rejected.clone(),
                            guard: None,
                            expression: None,
                            feel_expression: None,
                        },
                    ],
                    coverage: None,
                },
            ),
            (
                approved.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "approve"),
                    next: rejected.clone(),
                },
            ),
            (rejected, Node::End),
        ],
    )
    .unwrap()
}

#[test]
fn gateway_evaluation_is_typed_and_deterministic() {
    let definition = gateway_definition();
    let configuration = configuration(2);
    let variables = BTreeMap::from([("approved".into(), WorkflowValue::Boolean(true))]);
    let events = decide(
        &definition,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 7,
        },
        DecisionContext {
            configuration: &configuration,
            variables: &variables,
        },
    )
    .unwrap();
    assert!(matches!(
        &events[1],
        DomainEvent::ServiceTaskActivated { node_id, .. } if node_id.as_str() == "approved"
    ));
    assert_eq!(
        events,
        decide(
            &definition,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 7
            },
            DecisionContext {
                configuration: &configuration,
                variables: &variables
            },
        )
        .unwrap()
    );
}

#[test]
fn gateway_guard_fails_closed_for_missing_or_wrong_type_variable() {
    let definition = gateway_definition();
    let configuration = configuration(2);
    let command = Command::StartWorkflow {
        tenant_id: id(TenantId::new, "tenant-a"),
        occurred_at_epoch_ms: 7,
    };
    let missing = BTreeMap::new();
    assert_eq!(
        decide(
            &definition,
            &InstanceState::default(),
            &command,
            DecisionContext {
                configuration: &configuration,
                variables: &missing,
            },
        ),
        Err(DomainError::GuardVariableMissing("approved".into()))
    );

    let wrong_type = BTreeMap::from([("approved".into(), WorkflowValue::Integer(1))]);
    assert!(matches!(
        decide(
            &definition,
            &InstanceState::default(),
            &command,
            DecisionContext {
                configuration: &configuration,
                variables: &wrong_type,
            },
        ),
        Err(DomainError::GuardTypeMismatch { .. })
    ));
}

#[test]
fn exhaustive_gateway_without_default_uses_valid_coverage_proof() {
    let start = id(NodeId::new, "start");
    let gateway = id(NodeId::new, "route");
    let approved = id(NodeId::new, "approved");
    let rejected = id(NodeId::new, "rejected");
    let definition = WorkflowDefinition::new(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "routing"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        [
            (
                start,
                Node::Start {
                    next: gateway.clone(),
                },
            ),
            (
                gateway,
                Node::ExclusiveGateway {
                    transitions: vec![
                        GuardedTransition {
                            target: approved.clone(),
                            guard: Some(GuardExpression {
                                variable: "approved".into(),
                                operator: ComparisonOperator::Equal,
                                literal: WorkflowValue::Boolean(true),
                            }),
                            expression: None,
                            feel_expression: None,
                        },
                        GuardedTransition {
                            target: rejected.clone(),
                            guard: Some(GuardExpression {
                                variable: "approved".into(),
                                operator: ComparisonOperator::Equal,
                                literal: WorkflowValue::Boolean(false),
                            }),
                            expression: None,
                            feel_expression: None,
                        },
                    ],
                    coverage: Some(GatewayCoverage {
                        variable: "approved".into(),
                        domain: GatewayCoverageDomain::Boolean,
                    }),
                },
            ),
            (
                approved.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "approve"),
                    next: rejected.clone(),
                },
            ),
            (rejected, Node::End),
        ],
    )
    .unwrap();
    let configuration = configuration(2);
    let variables = BTreeMap::from([("approved".into(), WorkflowValue::Boolean(true))]);
    let events = decide(
        &definition,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 7,
        },
        DecisionContext {
            configuration: &configuration,
            variables: &variables,
        },
    )
    .unwrap();
    assert!(matches!(
        &events[1],
        DomainEvent::ServiceTaskActivated { node_id, .. } if node_id == &approved
    ));
}

#[test]
#[allow(clippy::too_many_lines)]
fn decision_task_evaluates_table_and_persists_outputs_for_replay() {
    let start = id(NodeId::new, "start");
    let decision = id(NodeId::new, "risk");
    let gateway = id(NodeId::new, "route");
    let approved = id(NodeId::new, "approved");
    let rejected = id(NodeId::new, "rejected");
    let definition = WorkflowDefinition::new_with_decisions(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "routing"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        [
            (
                start,
                Node::Start {
                    next: decision.clone(),
                },
            ),
            (
                decision,
                Node::DecisionTask {
                    decision_table_id: "risk-table".into(),
                    next: gateway.clone(),
                },
            ),
            (
                gateway,
                Node::ExclusiveGateway {
                    transitions: vec![
                        GuardedTransition {
                            target: approved.clone(),
                            guard: Some(GuardExpression {
                                variable: "approved".into(),
                                operator: ComparisonOperator::Equal,
                                literal: WorkflowValue::Boolean(true),
                            }),
                            expression: None,
                            feel_expression: None,
                        },
                        GuardedTransition {
                            target: rejected.clone(),
                            guard: None,
                            expression: None,
                            feel_expression: None,
                        },
                    ],
                    coverage: None,
                },
            ),
            (
                approved.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "manual-review"),
                    next: rejected.clone(),
                },
            ),
            (rejected, Node::End),
        ],
        [DecisionTable {
            id: "risk-table".into(),
            hit_policy: HitPolicy::First,
            inputs: vec![DecisionInput {
                name: "amount".into(),
                value_type: WorkflowValueType::Integer,
            }],
            outputs: vec![DecisionOutput {
                name: "approved".into(),
                value_type: WorkflowValueType::Boolean,
            }],
            rules: vec![
                DecisionRule {
                    id: "low".into(),
                    input_tests: vec![UnaryTest::IntegerInterval(IntegerInterval {
                        lower: None,
                        upper: Some(99),
                    })],
                    output_values: vec![WorkflowValue::Boolean(false)],
                },
                DecisionRule {
                    id: "high".into(),
                    input_tests: vec![UnaryTest::IntegerInterval(IntegerInterval {
                        lower: Some(100),
                        upper: None,
                    })],
                    output_values: vec![WorkflowValue::Boolean(true)],
                },
            ],
        }],
    )
    .unwrap();
    let configuration = configuration(3);
    let variables = BTreeMap::from([("amount".into(), WorkflowValue::Integer(150))]);
    let events = decide(
        &definition,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 7,
        },
        DecisionContext {
            configuration: &configuration,
            variables: &variables,
        },
    )
    .unwrap();
    assert!(matches!(
        &events[1],
        DomainEvent::DecisionTaskEvaluated { outputs, .. }
            if outputs.get("approved") == Some(&WorkflowValue::Boolean(true))
    ));
    assert!(matches!(
        &events[2],
        DomainEvent::ServiceTaskActivated { node_id, .. } if node_id == &approved
    ));
    let replayed = rehydrate(None, &events);
    assert_eq!(
        replayed.variables.get("approved"),
        Some(&WorkflowValue::Boolean(true))
    );
}

#[test]
fn parallel_tokens_wait_for_every_branch_and_replay_deterministically() {
    let start = id(NodeId::new, "start");
    let split = id(NodeId::new, "fork");
    let left = id(NodeId::new, "left");
    let right = id(NodeId::new, "right");
    let join = id(NodeId::new, "join");
    let end = id(NodeId::new, "end");
    let definition = WorkflowDefinition::new(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "parallel"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        [
            (
                start,
                Node::Start {
                    next: split.clone(),
                },
            ),
            (
                split.clone(),
                Node::ParallelSplit {
                    targets: vec![left.clone(), right.clone()],
                    join: join.clone(),
                },
            ),
            (
                left.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "left-task"),
                    next: join.clone(),
                },
            ),
            (
                right.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "right-task"),
                    next: join.clone(),
                },
            ),
            (
                join.clone(),
                Node::ParallelJoin {
                    split,
                    next: end.clone(),
                },
            ),
            (end, Node::End),
        ],
    )
    .unwrap();
    let configuration = configuration(6);
    let variables = BTreeMap::new();
    let context = DecisionContext {
        configuration: &configuration,
        variables: &variables,
    };
    let started = decide(
        &definition,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 1,
        },
        context,
    )
    .unwrap();
    let after_start = rehydrate(None, &started);
    assert_eq!(after_start.active_tokens.len(), 2);
    assert_eq!(after_start.pending_gateway_joins[&join].expected_tokens, 2);

    let left_completed = decide(
        &definition,
        &after_start,
        &Command::CompleteServiceTask {
            node_id: left,
            outputs: BTreeMap::new(),
            occurred_at_epoch_ms: 2,
        },
        context,
    )
    .unwrap();
    let after_left = rehydrate(Some(after_start), &left_completed);
    assert_eq!(after_left.pending_gateway_joins[&join].arrived_tokens, 1);
    assert!(!matches!(after_left.lifecycle, Lifecycle::Completed));

    let right_completed = decide(
        &definition,
        &after_left,
        &Command::CompleteServiceTask {
            node_id: right,
            outputs: BTreeMap::new(),
            occurred_at_epoch_ms: 3,
        },
        context,
    )
    .unwrap();
    let history = [started, left_completed, right_completed].concat();
    let replayed = rehydrate(None, &history);
    assert_eq!(replayed.lifecycle, Lifecycle::Completed);
    assert_eq!(replayed, rehydrate(None, &history));
}

#[test]
fn inclusive_split_persists_only_selected_branch_obligations() {
    let start = id(NodeId::new, "start");
    let split = id(NodeId::new, "inclusive-fork");
    let left = id(NodeId::new, "left");
    let right = id(NodeId::new, "right");
    let fallback = id(NodeId::new, "fallback");
    let join = id(NodeId::new, "inclusive-join");
    let end = id(NodeId::new, "end");
    let task = |task_type: &str| Node::ServiceTask {
        task_type: id(TaskType::new, task_type),
        next: join.clone(),
    };
    let definition = WorkflowDefinition::new(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "inclusive"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        [
            (
                start,
                Node::Start {
                    next: split.clone(),
                },
            ),
            (
                split.clone(),
                Node::InclusiveSplit {
                    transitions: vec![
                        GuardedTransition {
                            target: left.clone(),
                            guard: Some(GuardExpression {
                                variable: "left".into(),
                                operator: ComparisonOperator::Equal,
                                literal: WorkflowValue::Boolean(true),
                            }),
                            expression: None,
                            feel_expression: None,
                        },
                        GuardedTransition {
                            target: right.clone(),
                            guard: Some(GuardExpression {
                                variable: "right".into(),
                                operator: ComparisonOperator::Equal,
                                literal: WorkflowValue::Boolean(true),
                            }),
                            expression: None,
                            feel_expression: None,
                        },
                        GuardedTransition {
                            target: fallback.clone(),
                            guard: None,
                            expression: None,
                            feel_expression: None,
                        },
                    ],
                    coverage: None,
                    join: Some(join.clone()),
                },
            ),
            (left.clone(), task("left-task")),
            (right.clone(), task("right-task")),
            (fallback.clone(), task("fallback-task")),
            (
                join.clone(),
                Node::InclusiveJoin {
                    split: Some(split),
                    next: end.clone(),
                },
            ),
            (end, Node::End),
        ],
    )
    .unwrap();
    let configuration = configuration(6);
    let variables = BTreeMap::from([
        ("left".into(), WorkflowValue::Boolean(true)),
        ("right".into(), WorkflowValue::Boolean(true)),
    ]);
    let events = decide(
        &definition,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 1,
        },
        DecisionContext {
            configuration: &configuration,
            variables: &variables,
        },
    )
    .unwrap();
    assert!(matches!(
        &events[1],
        DomainEvent::GatewaySplitActivated { selected_targets, .. }
            if selected_targets == &vec![left.clone(), right.clone()]
    ));
    let state = rehydrate(None, &events);
    assert_eq!(state.pending_gateway_joins[&join].expected_tokens, 2);
    assert!(!state.active_tokens.contains_key(&fallback));
}

fn multi_instance_definition(mode: MultiInstanceMode) -> WorkflowDefinition {
    let start = id(NodeId::new, "start");
    let task = id(NodeId::new, "notify");
    let end = id(NodeId::new, "end");
    WorkflowDefinition::new_with_execution_contracts(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "notifications"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        [
            (start, Node::Start { next: task.clone() }),
            (
                task.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "notify-recipient"),
                    next: end.clone(),
                },
            ),
            (end, Node::End),
        ],
        std::iter::empty(),
        WorkflowExecutionContracts {
            node_metadata: vec![(
                task,
                NodeExecutionMetadata {
                    multi_instance: Some(MultiInstanceDefinition {
                        mode,
                        collection_expression: Some("${recipients}".into()),
                        item_variable: Some("recipient".into()),
                        cardinality_expression: None,
                        max_parallelism: (mode == MultiInstanceMode::Parallel).then_some(2),
                        completion_condition: None,
                        completion_feel_expression: None,
                        aggregations: Vec::new(),
                    }),
                    properties: Vec::new(),
                    owner_scope_id: None,
                    listeners: Vec::new(),
                                    standard_loop: None,
                    compensation_handler_id: None,
                },
            )],
            ..WorkflowExecutionContracts::default()
        },
    )
    .unwrap()
}

fn cardinality_multi_instance_definition(
    cardinality: u32,
    max_parallelism: u32,
    completion_after: Option<u32>,
) -> WorkflowDefinition {
    let start = id(NodeId::new, "start");
    let task = id(NodeId::new, "batch-item");
    let end = id(NodeId::new, "end");
    WorkflowDefinition::new_with_execution_contracts(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "batch"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        [
            (start, Node::Start { next: task.clone() }),
            (
                task.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "batch-item"),
                    next: end.clone(),
                },
            ),
            (end, Node::End),
        ],
        std::iter::empty(),
        WorkflowExecutionContracts {
            node_metadata: vec![(
                task,
                NodeExecutionMetadata {
                    multi_instance: Some(MultiInstanceDefinition {
                        mode: MultiInstanceMode::Parallel,
                        collection_expression: None,
                        item_variable: None,
                        cardinality_expression: Some(cardinality.to_string()),
                        max_parallelism: Some(max_parallelism),
                        completion_condition: completion_after.map(|count| {
                            BooleanExpression::Comparison(GuardExpression {
                                variable: "nrOfCompletedInstances".into(),
                                operator: ComparisonOperator::GreaterThanOrEqual,
                                literal: WorkflowValue::Integer(i64::from(count)),
                            })
                        }),
                        completion_feel_expression: None,
                        aggregations: Vec::new(),
                    }),
                    properties: Vec::new(),
                    owner_scope_id: None,
                    listeners: Vec::new(),
                                    standard_loop: None,
                    compensation_handler_id: None,
                },
            )],
            ..WorkflowExecutionContracts::default()
        },
    )
    .unwrap()
}

fn boundary_definition(multi_instance: bool, cancel_activity: bool) -> WorkflowDefinition {
    let start = id(NodeId::new, "start");
    let task = id(NodeId::new, "work");
    let normal_end = id(NodeId::new, "normal-end");
    let recovery = id(NodeId::new, "recovery");
    let recovery_end = id(NodeId::new, "recovery-end");
    let boundary = id(NodeId::new, "timeout");
    WorkflowDefinition::new_with_execution_contracts(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "boundary"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        [
            (start, Node::Start { next: task.clone() }),
            (
                task.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "work"),
                    next: normal_end.clone(),
                },
            ),
            (normal_end, Node::End),
            (
                recovery.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "recover"),
                    next: recovery_end.clone(),
                },
            ),
            (recovery_end, Node::End),
        ],
        std::iter::empty(),
        WorkflowExecutionContracts {
            boundary_events: vec![(
                task.clone(),
                BoundaryEventDefinition {
                    id: boundary,
                    cancel_activity,
                    target: recovery,
                    trigger: BoundaryTrigger::Timer {
                        kind: BoundaryTimerKind::Duration,
                        expression: "PT5M".into(),
                    },
                },
            )],
            node_metadata: multi_instance
                .then(|| {
                    (
                        task,
                        NodeExecutionMetadata {
                            multi_instance: Some(MultiInstanceDefinition {
                                mode: MultiInstanceMode::Parallel,
                                collection_expression: None,
                                item_variable: None,
                                cardinality_expression: Some("3".into()),
                                max_parallelism: Some(2),
                                completion_condition: None,
                                completion_feel_expression: None,
                                aggregations: Vec::new(),
                            }),
                            properties: Vec::new(),
                            owner_scope_id: None,
                            listeners: Vec::new(),
                                                    standard_loop: None,
                            compensation_handler_id: None,
                        },
                    )
                })
                .into_iter()
                .collect(),
            properties: Vec::new(),
            case_models: Vec::new(),
            compilation_profile: CompilationProfile::Strict,
            process_listeners: Vec::new(),
            conditional_triggers: BTreeMap::new(),
        },
    )
    .unwrap()
}

fn apply(state: &InstanceState, events: &[DomainEvent]) -> InstanceState {
    rehydrate(Some(state.clone()), events)
}

#[test]
fn parallel_multi_instance_replenishes_bounded_slots_and_fans_in_durably() {
    let definition = multi_instance_definition(MultiInstanceMode::Parallel);
    let configuration = configuration(16);
    let variables = BTreeMap::from([(
        "recipients".into(),
        WorkflowValue::List(vec![
            WorkflowValue::String("a".into()),
            WorkflowValue::String("b".into()),
            WorkflowValue::String("c".into()),
        ]),
    )]);
    let start = decide(
        &definition,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 10,
        },
        DecisionContext {
            configuration: &configuration,
            variables: &variables,
        },
    )
    .unwrap();
    assert_eq!(start.len(), 4);
    assert!(matches!(
        &start[1],
        DomainEvent::MultiInstanceStarted {
            total_instances: 3,
            max_parallelism: 2,
            items,
            ..
        } if items.len() == 3
    ));
    let mut state = rehydrate(None, &start);
    let active = &state.active_multi_instances[&id(NodeId::new, "notify")];
    assert_eq!(active.active_iterations, BTreeSet::from([0, 1]));
    assert_eq!(active.next_iteration, 2);

    let complete = |state: &InstanceState, iteration| {
        decide(
            &definition,
            state,
            &Command::CompleteMultiInstanceIteration {
                node_id: id(NodeId::new, "notify"),
                iteration,
                outputs: BTreeMap::new(),
                occurred_at_epoch_ms: 20 + u64::from(iteration),
            },
            DecisionContext {
                configuration: &configuration,
                variables: &BTreeMap::new(),
            },
        )
        .unwrap()
    };
    let completed_zero = complete(&state, 0);
    assert!(matches!(
        &completed_zero[1],
        DomainEvent::MultiInstanceIterationActivated {
            iteration: 2,
            item: Some(WorkflowValue::String(value)),
            ..
        } if value == "c"
    ));
    state = apply(&state, &completed_zero);
    state = apply(&state, &complete(&state, 1));
    let final_events = complete(&state, 2);
    assert!(matches!(
        final_events.as_slice(),
        [
            DomainEvent::MultiInstanceIterationCompleted { .. },
            DomainEvent::MultiInstanceCompleted { .. },
            DomainEvent::WorkflowCompleted { .. }
        ]
    ));
    state = apply(&state, &final_events);
    assert_eq!(state.lifecycle, Lifecycle::Completed);
    assert!(state.active_multi_instances.is_empty());
    assert_eq!(state.sequence, 10);
}

#[test]
fn sequential_multi_instance_activates_exactly_one_materialized_item() {
    let definition = multi_instance_definition(MultiInstanceMode::Sequential);
    let configuration = configuration(16);
    let variables = BTreeMap::from([(
        "recipients".into(),
        WorkflowValue::List(vec![
            WorkflowValue::String("first".into()),
            WorkflowValue::String("second".into()),
        ]),
    )]);
    let events = decide(
        &definition,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 1,
        },
        DecisionContext {
            configuration: &configuration,
            variables: &variables,
        },
    )
    .unwrap();
    assert_eq!(events.len(), 3);
    assert!(matches!(
        &events[2],
        DomainEvent::MultiInstanceIterationActivated {
            iteration: 0,
            item: Some(WorkflowValue::String(value)),
            ..
        } if value == "first"
    ));
}

proptest! {
    #[test]
    fn multi_instance_incremental_evolution_equals_full_replay(
        cardinality in 1_u32..24,
        requested_parallelism in 1_u32..8,
    ) {
        let max_parallelism = requested_parallelism.min(cardinality);
        let definition = cardinality_multi_instance_definition(cardinality, max_parallelism, None);
        let configuration = configuration(64);
        let empty = BTreeMap::new();
        let mut all_events = decide(
            &definition,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 1,
            },
            DecisionContext {
                configuration: &configuration,
                variables: &empty,
            },
        ).unwrap();
        let mut state = rehydrate(None, &all_events);
        while state.lifecycle != Lifecycle::Completed {
            let iteration = *state.active_multi_instances
                [&id(NodeId::new, "batch-item")]
                .active_iterations
                .iter()
                .next()
                .expect("an incomplete bounded fan-out has an active iteration");
            let events = decide(
                &definition,
                &state,
                &Command::CompleteMultiInstanceIteration {
                    node_id: id(NodeId::new, "batch-item"),
                    iteration,
                    outputs: BTreeMap::new(),
                    occurred_at_epoch_ms: u64::from(iteration) + 2,
                },
                DecisionContext {
                    configuration: &configuration,
                    variables: &empty,
                },
            ).unwrap();
            state = apply(&state, &events);
            all_events.extend(events);
        }
        prop_assert_eq!(state, rehydrate(None, &all_events));
        prop_assert_eq!(
            all_events.iter().filter(|event| matches!(
                event,
                DomainEvent::MultiInstanceIterationCompleted { .. }
            )).count(),
            cardinality as usize,
        );
    }
}

#[test]
fn completion_condition_finishes_parallel_multi_instance_and_records_cancellation() {
    let definition = cardinality_multi_instance_definition(5, 2, Some(2));
    let configuration = configuration(16);
    let empty = BTreeMap::new();
    let started = decide(
        &definition,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 1,
        },
        DecisionContext {
            configuration: &configuration,
            variables: &empty,
        },
    )
    .unwrap();
    let mut state = rehydrate(None, &started);
    for iteration in [0, 1] {
        let events = decide(
            &definition,
            &state,
            &Command::CompleteMultiInstanceIteration {
                node_id: id(NodeId::new, "batch-item"),
                iteration,
                outputs: BTreeMap::new(),
                occurred_at_epoch_ms: u64::from(iteration) + 2,
            },
            DecisionContext {
                configuration: &configuration,
                variables: &empty,
            },
        )
        .unwrap();
        if iteration == 1 {
            assert!(events.iter().any(|event| matches!(
                event,
                DomainEvent::MultiInstanceCompleted {
                    completion_condition_satisfied: true,
                    cancelled_iterations,
                    ..
                } if cancelled_iterations == &[2]
            )));
            assert!(!events.iter().any(|event| matches!(
                event,
                DomainEvent::MultiInstanceIterationActivated { iteration: 3, .. }
            )));
        }
        state = apply(&state, &events);
    }
    assert_eq!(state.lifecycle, Lifecycle::Completed);
    assert!(state.active_multi_instances.is_empty());
}

#[test]
fn interrupting_user_task_boundary_emits_authoritative_cancellation() {
    let start = id(NodeId::new, "start");
    let review = id(NodeId::new, "review");
    let normal_end = id(NodeId::new, "normal-end");
    let recovery = id(NodeId::new, "recovery");
    let recovery_end = id(NodeId::new, "recovery-end");
    let definition = WorkflowDefinition::new_with_execution_contracts(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "approval"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        [
            (
                start,
                Node::Start {
                    next: review.clone(),
                },
            ),
            (
                review.clone(),
                Node::UserTask {
                    task_type: id(TaskType::new, "review"),
                    assignment_policy_ref: "reviewers".into(),
                    form_key: None,
                    result_variable: "decision".into(),
                    next: normal_end.clone(),
                },
            ),
            (normal_end, Node::End),
            (
                recovery.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "recover"),
                    next: recovery_end.clone(),
                },
            ),
            (recovery_end, Node::End),
        ],
        std::iter::empty(),
        WorkflowExecutionContracts {
            boundary_events: vec![(
                review.clone(),
                BoundaryEventDefinition {
                    id: id(NodeId::new, "review-timeout"),
                    cancel_activity: true,
                    target: recovery,
                    trigger: BoundaryTrigger::Timer {
                        kind: BoundaryTimerKind::Duration,
                        expression: "PT5M".into(),
                    },
                },
            )],
            ..WorkflowExecutionContracts::default()
        },
    )
    .unwrap();
    let configuration = configuration(16);
    let empty = BTreeMap::new();
    let started = decide(
        &definition,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 1,
        },
        DecisionContext {
            configuration: &configuration,
            variables: &empty,
        },
    )
    .unwrap();
    let active = rehydrate(None, &started);
    let triggered = decide(
        &definition,
        &active,
        &Command::TriggerBoundaryEvent {
            boundary_event_id: id(NodeId::new, "review-timeout"),
            occurred_at_epoch_ms: 2,
        },
        DecisionContext {
            configuration: &configuration,
            variables: &empty,
        },
    )
    .unwrap();

    assert!(triggered.iter().any(|event| matches!(
        event,
        DomainEvent::UserTaskCancelled { node_id, reason, .. }
            if node_id == &review && reason == "boundary:review-timeout"
    )));
    let replayed = rehydrate(Some(active), &triggered);
    assert!(!replayed.active_tokens.contains_key(&review));
}

#[test]
#[allow(clippy::too_many_lines)]
fn retained_subprocess_scope_lifecycle_is_durable_and_replay_deterministic() {
    let start = id(NodeId::new, "start");
    let scope = id(NodeId::new, "review");
    let inner_start = id(NodeId::new, "review-start");
    let task = id(NodeId::new, "review-task");
    let inner_end = id(NodeId::new, "review-end");
    let end = id(NodeId::new, "end");
    let child_metadata = |owner_scope_id: NodeId| NodeExecutionMetadata {
        multi_instance: None,
        properties: Vec::new(),
        owner_scope_id: Some(owner_scope_id),
        listeners: Vec::new(),
            standard_loop: None,
        compensation_handler_id: None,
    };
    let definition = WorkflowDefinition::new_with_execution_contracts(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "retained-scope"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        [
            (
                start,
                Node::Start {
                    next: scope.clone(),
                },
            ),
            (
                scope.clone(),
                Node::SubProcess {
                    start: inner_start.clone(),
                    end: inner_end.clone(),
                    next: end.clone(),
                },
            ),
            (inner_start.clone(), Node::Start { next: task.clone() }),
            (
                task.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "review"),
                    next: inner_end.clone(),
                },
            ),
            (inner_end.clone(), Node::End),
            (end, Node::End),
        ],
        std::iter::empty(),
        WorkflowExecutionContracts {
            boundary_events: Vec::new(),
            node_metadata: vec![
                (inner_start, child_metadata(scope.clone())),
                (task.clone(), child_metadata(scope.clone())),
                (inner_end, child_metadata(scope.clone())),
            ],
            properties: Vec::new(),
            case_models: Vec::new(),
            compilation_profile: CompilationProfile::Strict,
            process_listeners: Vec::new(),
            conditional_triggers: BTreeMap::new(),
        },
    )
    .unwrap();
    let configuration = configuration(16);
    let empty = BTreeMap::new();
    let started = decide(
        &definition,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 1,
        },
        DecisionContext {
            configuration: &configuration,
            variables: &empty,
        },
    )
    .unwrap();
    assert!(matches!(
        &started[1],
        DomainEvent::ScopeEntered {
            scope_instance_id,
            scope_node_id,
            invocation: 1,
            ..
        } if scope_instance_id.as_str() == "review#1" && scope_node_id == &scope
    ));
    let active = rehydrate(None, &started);
    assert_eq!(active.active_scopes.len(), 1);
    assert_eq!(active.scope_invocation_counts.get(&scope), Some(&1));

    let completed = decide(
        &definition,
        &active,
        &Command::CompleteServiceTask {
            node_id: task,
            outputs: BTreeMap::from([(
                "service_result".into(),
                WorkflowValue::String("accepted".into()),
            )]),
            occurred_at_epoch_ms: 2,
        },
        DecisionContext {
            configuration: &configuration,
            variables: &empty,
        },
    )
    .unwrap();
    assert!(completed.iter().any(|event| matches!(
        event,
        DomainEvent::ScopeCompleted {
            scope_instance_id,
            scope_node_id,
            ..
        } if scope_instance_id.as_str() == "review#1" && scope_node_id == &scope
    )));
    let all_events = [started, completed].concat();
    let final_state = rehydrate(None, &all_events);
    assert_eq!(final_state.lifecycle, Lifecycle::Completed);
    assert_eq!(
        final_state.variables.get("service_result"),
        Some(&WorkflowValue::String("accepted".into()))
    );
    assert!(final_state.active_scopes.is_empty());
    assert_eq!(final_state.scope_invocation_counts.get(&scope), Some(&1));
    assert_eq!(final_state, rehydrate(None, &all_events));
}

#[test]
fn interrupting_boundary_cancels_all_active_multi_instance_iterations() {
    let definition = boundary_definition(true, true);
    let configuration = configuration(16);
    let empty = BTreeMap::new();
    let started = decide(
        &definition,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 1,
        },
        DecisionContext {
            configuration: &configuration,
            variables: &empty,
        },
    )
    .unwrap();
    let state = rehydrate(None, &started);
    let triggered = decide(
        &definition,
        &state,
        &Command::TriggerBoundaryEvent {
            boundary_event_id: id(NodeId::new, "timeout"),
            occurred_at_epoch_ms: 2,
        },
        DecisionContext {
            configuration: &configuration,
            variables: &empty,
        },
    )
    .unwrap();
    assert!(matches!(
        &triggered[0],
        DomainEvent::BoundaryEventTriggered {
            cancel_activity: true,
            cancelled_iterations,
            ..
        } if cancelled_iterations == &vec![0, 1]
    ));
    let recovered = apply(&state, &triggered);
    assert!(recovered.active_multi_instances.is_empty());
    assert!(recovered.active_boundary_subscriptions.is_empty());
    assert_eq!(
        recovered.active_tokens,
        BTreeMap::from([(id(NodeId::new, "recovery"), 1)])
    );
    assert_eq!(recovered, rehydrate(None, &[started, triggered].concat()));
}

#[test]
fn non_interrupting_boundary_branch_completes_without_cancelling_owner() {
    let definition = boundary_definition(false, false);
    let configuration = configuration(16);
    let empty = BTreeMap::new();
    let started = decide(
        &definition,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 1,
        },
        DecisionContext {
            configuration: &configuration,
            variables: &empty,
        },
    )
    .unwrap();
    let mut state = rehydrate(None, &started);
    let triggered = decide(
        &definition,
        &state,
        &Command::TriggerBoundaryEvent {
            boundary_event_id: id(NodeId::new, "timeout"),
            occurred_at_epoch_ms: 2,
        },
        DecisionContext {
            configuration: &configuration,
            variables: &empty,
        },
    )
    .unwrap();
    state = apply(&state, &triggered);
    assert_eq!(state.active_tokens.len(), 2);
    assert!(
        state
            .active_boundary_subscriptions
            .contains_key(&id(NodeId::new, "timeout"))
    );
    let recovery_completed = decide(
        &definition,
        &state,
        &Command::CompleteServiceTask {
            node_id: id(NodeId::new, "recovery"),
            outputs: BTreeMap::new(),
            occurred_at_epoch_ms: 3,
        },
        DecisionContext {
            configuration: &configuration,
            variables: &empty,
        },
    )
    .unwrap();
    assert!(matches!(
        recovery_completed.last(),
        Some(DomainEvent::WorkflowBranchCompleted { .. })
    ));
    state = apply(&state, &recovery_completed);
    assert_eq!(state.active_tokens.len(), 1);
    let owner_completed = decide(
        &definition,
        &state,
        &Command::CompleteServiceTask {
            node_id: id(NodeId::new, "work"),
            outputs: BTreeMap::new(),
            occurred_at_epoch_ms: 4,
        },
        DecisionContext {
            configuration: &configuration,
            variables: &empty,
        },
    )
    .unwrap();
    assert!(matches!(
        owner_completed.last(),
        Some(DomainEvent::WorkflowCompleted { .. })
    ));
    state = apply(&state, &owner_completed);
    assert!(state.active_boundary_subscriptions.is_empty());
}

#[test]
#[allow(clippy::too_many_lines)]
fn user_and_script_tasks_have_typed_durable_lifecycle_and_replay() {
    let start = id(NodeId::new, "start");
    let review = id(NodeId::new, "review");
    let calculate = id(NodeId::new, "calculate");
    let end = id(NodeId::new, "end");
    let definition = WorkflowDefinition::new(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "approval"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        [
            (
                start,
                Node::Start {
                    next: review.clone(),
                },
            ),
            (
                review.clone(),
                Node::UserTask {
                    task_type: id(TaskType::new, "review-request"),
                    assignment_policy_ref: "approval-reviewers".into(),
                    form_key: Some("approval-form-v2".into()),
                    result_variable: "review_result".into(),
                    next: calculate.clone(),
                },
            ),
            (
                calculate.clone(),
                Node::ScriptTask {
                    task_type: id(TaskType::new, "calculate-risk"),
                    implementation_ref: "wasm://risk/calculate".into(),
                    implementation_version: "sha256:abc123".into(),
                    next: end.clone(),
                },
            ),
            (end, Node::End),
        ],
    )
    .unwrap();
    let configuration = configuration(8);
    let variables = BTreeMap::new();
    let context = DecisionContext {
        configuration: &configuration,
        variables: &variables,
    };

    let started = decide(
        &definition,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 10,
        },
        context,
    )
    .unwrap();
    assert!(matches!(
        &started[1],
        DomainEvent::UserTaskActivated {
            assignment_policy_ref,
            form_key: Some(form_key),
            ..
        } if assignment_policy_ref == "approval-reviewers" && form_key == "approval-form-v2"
    ));
    let user_state = rehydrate(None, &started);

    let user_completed = decide(
        &definition,
        &user_state,
        &Command::CompleteUserTask {
            node_id: review,
            decision: "approved".into(),
            form_version_id: String::new(),
            outputs: BTreeMap::new(),
            occurred_at_epoch_ms: 20,
        },
        context,
    )
    .unwrap();
    assert!(matches!(
        &user_completed[1],
        DomainEvent::ScriptTaskActivated {
            implementation_ref,
            implementation_version,
            ..
        } if implementation_ref == "wasm://risk/calculate"
            && implementation_version == "sha256:abc123"
    ));
    let script_state = rehydrate(Some(user_state), &user_completed);
    assert_eq!(
        script_state.variables.get("review_result"),
        Some(&WorkflowValue::String("approved".into()))
    );

    let script_completed = decide(
        &definition,
        &script_state,
        &Command::CompleteScriptTask {
            node_id: calculate,
            outputs: BTreeMap::new(),
            occurred_at_epoch_ms: 30,
        },
        context,
    )
    .unwrap();
    assert!(matches!(
        script_completed.last(),
        Some(DomainEvent::WorkflowCompleted { .. })
    ));

    let once = rehydrate(Some(script_state.clone()), &script_completed);
    let twice = script_completed.iter().fold(script_state, evolve);
    assert_eq!(once, twice);
    assert_eq!(once.lifecycle, Lifecycle::Completed);
}

#[test]
#[allow(clippy::too_many_lines)]
fn service_and_user_task_illegal_transitions_fail_closed() {
    let configuration = configuration(8);
    let variables = BTreeMap::new();
    let context = DecisionContext {
        configuration: &configuration,
        variables: &variables,
    };
    let service = definition();
    assert!(matches!(
        decide(
            &service,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-b"),
                occurred_at_epoch_ms: 1,
            },
            context,
        ),
        Err(DomainError::TenantMismatch { .. })
    ));
    assert_eq!(
        decide(
            &service,
            &InstanceState::default(),
            &Command::CompleteServiceTask {
                node_id: id(NodeId::new, "task"),
                outputs: BTreeMap::new(),
                occurred_at_epoch_ms: 1,
            },
            context,
        ),
        Err(DomainError::NotStarted)
    );
    let started = decide(
        &service,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 1,
        },
        context,
    )
    .unwrap();
    let active = rehydrate(None, &started);
    let completed = decide(
        &service,
        &active,
        &Command::CompleteServiceTask {
            node_id: id(NodeId::new, "task"),
            outputs: BTreeMap::new(),
            occurred_at_epoch_ms: 2,
        },
        context,
    )
    .unwrap();
    let terminal = rehydrate(Some(active), &completed);
    assert_eq!(
        decide(
            &service,
            &terminal,
            &Command::CompleteServiceTask {
                node_id: id(NodeId::new, "task"),
                outputs: BTreeMap::new(),
                occurred_at_epoch_ms: 3,
            },
            context,
        ),
        Err(DomainError::AlreadyCompleted)
    );

    let start = id(NodeId::new, "start");
    let review = id(NodeId::new, "review");
    let end = id(NodeId::new, "end");
    let user = WorkflowDefinition::new(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "approval"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        [
            (
                start,
                Node::Start {
                    next: review.clone(),
                },
            ),
            (
                review.clone(),
                Node::UserTask {
                    task_type: id(TaskType::new, "review"),
                    assignment_policy_ref: "reviewers".into(),
                    form_key: None,
                    result_variable: "decision".into(),
                    next: end.clone(),
                },
            ),
            (end, Node::End),
        ],
    )
    .unwrap();
    let user_started = decide(
        &user,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 1,
        },
        context,
    )
    .unwrap();
    let user_active = rehydrate(None, &user_started);
    assert_eq!(
        decide(
            &user,
            &user_active,
            &Command::CompleteUserTask {
                node_id: review,
                decision: "   ".into(),
                form_version_id: String::new(),
                outputs: BTreeMap::new(),
                occurred_at_epoch_ms: 2,
            },
            context,
        ),
        Err(DomainError::InvalidUserTaskDecision(id(
            NodeId::new,
            "review"
        )))
    );
}

fn configuration(max_events_per_decision: u32) -> ResolvedConfigSnapshot {
    ResolvedConfigSnapshot::new(
        id(ConfigId::new, "engine"),
        id(ConfigVersion::new, "cfg-1"),
        id(PolicyVersion::new, "policy-1"),
        1,
        vec![
            ConfigurationScope::new(ScopeKind::Platform, "default")
                .expect("test scope must be valid"),
        ],
        [7; 32],
        EnginePolicy {
            snapshot_interval_events: 100,
            max_events_per_decision,
            max_multi_instance_cardinality: 10_000,
            default_multi_instance_parallelism: 32,
            boundary_runtime: BoundaryRuntimePolicy {
                projection_batch_size: 128,
                dispatch_batch_size: 32,
                max_dispatch_attempts: 5,
                retry_delay_ms: 1_000,
                lease_duration_ms: 30_000,
                max_timer_horizon_ms: 365 * 24 * 60 * 60 * 1_000,
                max_expression_bytes: 1_024,
                worker_id: "test-boundary-worker".into(),
                max_signal_id_bytes: 256,
                max_reference_bytes: 1_024,
                max_subscriptions_per_instance: 256,
                max_signal_broadcast_targets: crate::DEFAULT_MAX_SIGNAL_BROADCAST_TARGETS,
            },
            command_timeout_ms: 1_000,
            optimistic_conflict_retry: RetryPolicy {
                max_attempts: 3,
                initial_backoff_ms: 1,
                max_backoff_ms: 5,
                multiplier_millis: 2_000,
            },
            local_wasm: LocalWasmPolicy {
                max_module_bytes: 64 * 1024,
                max_input_bytes: 32 * 1024,
                max_output_bytes: 32 * 1024,
                max_memory_bytes: 2 * 64 * 1024,
                max_wasm_stack_bytes: 512 * 1024,
                max_table_elements: 1024,
                max_instances: 1,
                max_tables: 1,
                max_memories: 1,
                fuel: 100_000,
            },
            event_payload_key_scope: id(KeyScope::new, "tenant-a/operational"),
            authorization_audit_key_scope: id(KeyScope::new, "tenant-a/compliance-audit"),
            workers: EngineWorkerPolicy {
                poll_interval_ms: 100,
                outbox_batch_size: 128,
                outbox_retry: RetryPolicy {
                    max_attempts: 3,
                    initial_backoff_ms: 10,
                    max_backoff_ms: 100,
                    multiplier_millis: 2_000,
                },
                local_task_batch_size: 64,
                local_task_retry: RetryPolicy {
                    max_attempts: 3,
                    initial_backoff_ms: 10,
                    max_backoff_ms: 100,
                    multiplier_millis: 2_000,
                },
                remote: RemoteWorkerPolicy {
                    dispatch_batch_size: 32,
                    max_workers: 1_000,
                    max_credit_per_worker: 64,
                    max_capabilities_per_worker: 32,
                    lease_duration_ms: 30_000,
                    heartbeat_timeout_ms: 10_000,
                    max_identifier_bytes: 256,
                    max_protocol_version_bytes: 32,
                    stream_channel_capacity: 128,
                    max_input_bytes: 65_536,
                    max_output_bytes: 65_536,
                    max_attempts: 5,
                    retry_delay_ms: 1_000,
                },
            },
            max_loop_iterations: crate::DEFAULT_MAX_LOOP_ITERATIONS,
            max_expression_eval_steps: crate::DEFAULT_MAX_EXPRESSION_EVAL_STEPS,
            history_level: crate::DEFAULT_HISTORY_LEVEL,
        },
    )
    .expect("test configuration must be valid")
}

#[test]
fn rejects_unreachable_nodes() {
    let start = id(NodeId::new, "start");
    let end = id(NodeId::new, "end");
    let unreachable = id(NodeId::new, "orphan");
    let result = WorkflowDefinition::new(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "order"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        [
            (start, Node::Start { next: end.clone() }),
            (end, Node::End),
            (unreachable.clone(), Node::End),
        ],
    );
    assert_eq!(result, Err(DomainError::UnreachableNode(unreachable)));
}

#[test]
#[allow(clippy::too_many_lines)]
fn compiled_cmmn_sentries_drive_durable_case_lifecycle() {
    let start = id(NodeId::new, "start");
    let end = id(NodeId::new, "end");
    let model_id = id(CaseModelId::new, "claim");
    let stage_id = id(PlanItemId::new, "assessment");
    let milestone_id = id(PlanItemId::new, "approved");
    let documents_ready = id(SentryId::new, "documents-ready");
    let approved = id(SentryId::new, "approved-sentry");
    let definition = WorkflowDefinition::new_with_execution_contracts(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "claim-workflow"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        [(start, Node::Start { next: end.clone() }), (end, Node::End)],
        std::iter::empty(),
        WorkflowExecutionContracts {
            case_models: vec![CaseDefinition {
                id: model_id.clone(),
                name: "Claim".into(),
                stages: vec![CaseStageDefinition {
                    id: stage_id.clone(),
                    name: "Assessment".into(),
                    entry_sentry_ids: vec![documents_ready.clone()],
                    exit_sentry_ids: vec![approved.clone()],
                }],
                milestones: vec![CaseMilestoneDefinition {
                    id: milestone_id.clone(),
                    name: "Approved".into(),
                    entry_sentry_ids: vec![approved.clone()],
                }],
                sentries: vec![
                    CaseSentryDefinition {
                        id: documents_ready,
                        condition: BooleanExpression::Comparison(GuardExpression {
                            variable: "documents".into(),
                            operator: ComparisonOperator::Equal,
                            literal: WorkflowValue::Boolean(true),
                        }),
                    },
                    CaseSentryDefinition {
                        id: approved,
                        condition: BooleanExpression::Comparison(GuardExpression {
                            variable: "approved".into(),
                            operator: ComparisonOperator::Equal,
                            literal: WorkflowValue::Boolean(true),
                        }),
                    },
                ],
            }],
            ..WorkflowExecutionContracts::default()
        },
    )
    .unwrap();
    let configuration = configuration(16);
    let empty = BTreeMap::new();
    let case_id = id(CaseId::new, "case-1");
    let activated = decide(
        &definition,
        &InstanceState::default(),
        &Command::ActivateCase {
            case_id: case_id.clone(),
            case_model_id: model_id,
            occurred_at_epoch_ms: 10,
        },
        DecisionContext {
            configuration: &configuration,
            variables: &empty,
        },
    )
    .unwrap();
    let active = rehydrate(None, &activated);
    let facts = BTreeMap::from([
        ("approved".into(), WorkflowValue::Boolean(true)),
        ("documents".into(), WorkflowValue::Boolean(true)),
    ]);
    let completed = decide(
        &definition,
        &active,
        &Command::EvaluateCaseSentries {
            case_id: case_id.clone(),
            occurred_at_epoch_ms: 20,
        },
        DecisionContext {
            configuration: &configuration,
            variables: &facts,
        },
    )
    .unwrap();
    assert!(matches!(
        completed.last(),
        Some(DomainEvent::CaseCompleted { .. })
    ));
    let history = [activated, completed].concat();
    let replayed = rehydrate(None, &history);
    assert_eq!(
        replayed,
        history.iter().fold(InstanceState::default(), evolve)
    );
    assert_eq!(
        replayed.active_cases[&case_id].lifecycle,
        CaseLifecycle::Completed
    );
}

#[test]
fn compliance_termination_clears_executable_state_and_is_terminal() {
    let definition = definition();
    let configuration = configuration(8);
    let variables = BTreeMap::new();
    let started = decide(
        &definition,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 1,
        },
        DecisionContext {
            configuration: &configuration,
            variables: &variables,
        },
    )
    .unwrap();
    let active = rehydrate(None, &started);
    let terminated = evolve(
        active,
        &DomainEvent::WorkflowTerminatedForCompliance {
            policy_id: "policy-1".into(),
            request_digest: [7; 32],
            reason_code: "legal-deadline".into(),
            reconciliation_count: 1,
            occurred_at_epoch_ms: 2,
        },
    );

    assert_eq!(terminated.lifecycle, Lifecycle::TerminatedForCompliance);
    assert!(terminated.active_tokens.is_empty());
    assert_eq!(
        decide(
            &definition,
            &terminated,
            &Command::CompleteServiceTask {
                node_id: id(NodeId::new, "task"),
                outputs: BTreeMap::new(),
                occurred_at_epoch_ms: 3,
            },
            DecisionContext {
                configuration: &configuration,
                variables: &variables,
            },
        ),
        Err(DomainError::TerminatedForCompliance)
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(100))]

    // Feature: rust-bpm-platform, Property 4: approval decision follows the WIR branch
    #[test]
    fn approval_completion_activates_the_declared_decision_branch(approved in any::<bool>()) {
        let start = id(NodeId::new, "start");
        let review = id(NodeId::new, "review");
        let route = id(NodeId::new, "route");
        let accepted = id(NodeId::new, "accepted");
        let rejected = id(NodeId::new, "rejected");
        let end = id(NodeId::new, "end");
        let definition = WorkflowDefinition::new(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "approval"),
            id(WorkflowVersion::new, "1"),
            start.clone(),
            [
                (start, Node::Start { next: review.clone() }),
                (
                    review.clone(),
                    Node::UserTask {
                        task_type: id(TaskType::new, "review"),
                        assignment_policy_ref: "reviewers".into(),
                        form_key: None,
                        result_variable: "decision".into(),
                        next: route.clone(),
                    },
                ),
                (
                    route,
                    Node::ExclusiveGateway {
                        transitions: vec![
                            GuardedTransition {
                                target: accepted.clone(),
                                guard: Some(GuardExpression {
                                    variable: "decision".into(),
                                    operator: ComparisonOperator::Equal,
                                    literal: WorkflowValue::String("approved".into()),
                                }),
                                expression: None,
                                feel_expression: None,
                            },
                            GuardedTransition {
                                target: rejected.clone(),
                                guard: None,
                                expression: None,
                                feel_expression: None,
                            },
                        ],
                        coverage: None,
                    },
                ),
                (
                    accepted.clone(),
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "accept"),
                        next: end.clone(),
                    },
                ),
                (
                    rejected.clone(),
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "reject"),
                        next: end.clone(),
                    },
                ),
                (end, Node::End),
            ],
        ).unwrap();
        let configuration = configuration(8);
        let variables = BTreeMap::new();
        let context = DecisionContext {
            configuration: &configuration,
            variables: &variables,
        };
        let started = decide(
            &definition,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 1,
            },
            context,
        ).unwrap();
        let active = rehydrate(None, &started);
        let decision = if approved { "approved" } else { "rejected" };
        let completed = decide(
            &definition,
            &active,
            &Command::CompleteUserTask {
                node_id: review,
                decision: decision.into(),
                form_version_id: String::new(),
                outputs: BTreeMap::new(),
                occurred_at_epoch_ms: 2,
            },
            context,
        ).unwrap();
        let expected = if approved { accepted } else { rejected };
        let expected_was_activated = completed.iter().any(|event| {
            matches!(
                event,
                DomainEvent::ServiceTaskActivated { node_id, .. } if node_id == &expected
            )
        });
        prop_assert!(expected_was_activated);
    }

    // Feature: rust-bpm-platform, Property 11: deterministic replay
    #[test]
    fn replay_is_deterministic(started_at in any::<u64>(), completed_at in any::<u64>()) {
        let definition = definition();
        let configuration = configuration(2);
        let variables = BTreeMap::new();
        let context = DecisionContext {
            configuration: &configuration,
            variables: &variables,
        };
        let initial = InstanceState::default();
        let start_events = decide(
            &definition,
            &initial,
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: started_at,
            },
            context,
        ).expect("start must succeed");
        let active = rehydrate(None, &start_events);
        let completion_events = decide(
            &definition,
            &active,
            &Command::CompleteServiceTask {
                node_id: id(NodeId::new, "task"),
                outputs: BTreeMap::new(),
                occurred_at_epoch_ms: completed_at,
            },
            context,
        ).expect("completion must succeed");
        let history = [start_events, completion_events].concat();

        prop_assert_eq!(rehydrate(None, &history), rehydrate(None, &history));
        prop_assert_eq!(rehydrate(None, &history).lifecycle, Lifecycle::Completed);
    }

    // Feature: rust-bpm-platform, Property 53: versioned configuration controls behavior
    #[test]
    fn configured_decision_limit_is_enforced(limit in 1_u32..=2) {
        let definition = definition();
        let configuration = configuration(limit);
        let variables = BTreeMap::new();
        let result = decide(
            &definition,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 1,
            },
            DecisionContext {
                configuration: &configuration,
                variables: &variables,
            },
        );

        prop_assert_eq!(result.is_ok(), limit >= 2);
    }
}

#[test]
#[allow(clippy::too_many_lines)]
fn service_and_script_outputs_are_immediately_visible_at_next_gateway() {
    let start = id(NodeId::new, "start");
    let svc = id(NodeId::new, "svc");
    let script = id(NodeId::new, "script");
    let gw = id(NodeId::new, "gw");
    let ok_end = id(NodeId::new, "ok-end");
    let fail_end = id(NodeId::new, "fail-end");
    let def = WorkflowDefinition::new(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "io-flow"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        [
            (start, Node::Start { next: svc.clone() }),
            (
                svc.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "fetch"),
                    next: script.clone(),
                },
            ),
            (
                script.clone(),
                Node::ScriptTask {
                    task_type: id(TaskType::new, "score"),
                    implementation_ref: "wasm://score".into(),
                    implementation_version: "1".into(),
                    next: gw.clone(),
                },
            ),
            (
                gw,
                Node::ExclusiveGateway {
                    transitions: vec![
                        GuardedTransition {
                            target: ok_end.clone(),
                            guard: None,
                            expression: None,
                            feel_expression: Some(FeelExpr::Binary {
                                operator: crate::FeelBinaryOperator::Gte,
                                left: Box::new(FeelExpr::PathRef(vec!["score".into()])),
                                right: Box::new(FeelExpr::Literal(WorkflowValue::Integer(80))),
                            }),
                        },
                        GuardedTransition {
                            target: fail_end.clone(),
                            guard: None,
                            expression: None,
                            feel_expression: None,
                        },
                    ],
                    coverage: None,
                },
            ),
            (ok_end, Node::End),
            (fail_end, Node::End),
        ],
    )
    .unwrap();
    let cfg = configuration(16);
    let empty = BTreeMap::new();
    let ctx = DecisionContext {
        configuration: &cfg,
        variables: &empty,
    };
    let e1 = decide(
        &def,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 1,
        },
        ctx,
    )
    .unwrap();
    let s1 = rehydrate(None, &e1);
    let e2 = decide(
        &def,
        &s1,
        &Command::CompleteServiceTask {
            node_id: svc,
            outputs: BTreeMap::from([("base".into(), WorkflowValue::Integer(50))]),
            occurred_at_epoch_ms: 2,
        },
        ctx,
    )
    .unwrap();
    let s2 = rehydrate(Some(s1), &e2);
    let e3 = decide(
        &def,
        &s2,
        &Command::CompleteScriptTask {
            node_id: script,
            outputs: BTreeMap::from([("score".into(), WorkflowValue::Integer(95))]),
            occurred_at_epoch_ms: 3,
        },
        ctx,
    )
    .unwrap();
    let s3 = rehydrate(Some(s2), &e3);
    assert_eq!(s3.lifecycle, Lifecycle::Completed);
    assert_eq!(s3.variables.get("score"), Some(&WorkflowValue::Integer(95)));
}

#[test]
#[allow(clippy::too_many_lines)]
fn interrupting_boundary_on_nested_subprocess_destroys_scopes_and_tasks() {
    let start = id(NodeId::new, "start");
    let outer = id(NodeId::new, "outer");
    let outer_start = id(NodeId::new, "outer-start");
    let inner = id(NodeId::new, "inner");
    let inner_start = id(NodeId::new, "inner-start");
    let review = id(NodeId::new, "review");
    let inner_end = id(NodeId::new, "inner-end");
    let outer_end = id(NodeId::new, "outer-end");
    let escalated = id(NodeId::new, "escalated");
    let end = id(NodeId::new, "end");
    let timeout = id(NodeId::new, "outer-timeout");

    let child_meta = |owner: NodeId| NodeExecutionMetadata {
        multi_instance: None,
        properties: Vec::new(),
        owner_scope_id: Some(owner),
        listeners: Vec::new(),
            standard_loop: None,
        compensation_handler_id: None,
    };
    let def = WorkflowDefinition::new_with_execution_contracts(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "nested-scope"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        [
            (start, Node::Start { next: outer.clone() }),
            (
                outer.clone(),
                Node::SubProcess {
                    start: outer_start.clone(),
                    end: outer_end.clone(),
                    next: end.clone(),
                },
            ),
            (
                outer_start.clone(),
                Node::Start {
                    next: inner.clone(),
                },
            ),
            (
                inner.clone(),
                Node::SubProcess {
                    start: inner_start.clone(),
                    end: inner_end.clone(),
                    next: outer_end.clone(),
                },
            ),
            (
                inner_start.clone(),
                Node::Start {
                    next: review.clone(),
                },
            ),
            (
                review.clone(),
                Node::UserTask {
                    task_type: id(TaskType::new, "manual-review"),
                    assignment_policy_ref: "reviewers".into(),
                    form_key: None,
                    result_variable: "decision".into(),
                    next: inner_end.clone(),
                },
            ),
            (inner_end.clone(), Node::End),
            (outer_end.clone(), Node::End),
            (
                escalated.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "escalate"),
                    next: end.clone(),
                },
            ),
            (end, Node::End),
        ],
        std::iter::empty(),
        WorkflowExecutionContracts {
            boundary_events: vec![(
                outer.clone(),
                BoundaryEventDefinition {
                    id: timeout.clone(),
                    cancel_activity: true,
                    target: escalated.clone(),
                    trigger: BoundaryTrigger::Timer {
                        kind: BoundaryTimerKind::Duration,
                        expression: "PT1H".into(),
                    },
                },
            )],
            node_metadata: vec![
                (outer_start, child_meta(outer.clone())),
                (inner.clone(), child_meta(outer.clone())),
                (outer_end, child_meta(outer)),
                (inner_start, child_meta(inner.clone())),
                (review.clone(), child_meta(inner.clone())),
                (inner_end, child_meta(inner)),
            ],
            properties: Vec::new(),
            case_models: Vec::new(),
            compilation_profile: CompilationProfile::Standard,
            process_listeners: Vec::new(),
            conditional_triggers: BTreeMap::new(),
        },
    )
    .unwrap();
    let cfg = configuration(32);
    let empty = BTreeMap::new();
    let ctx = DecisionContext {
        configuration: &cfg,
        variables: &empty,
    };
    let started = decide(
        &def,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 1,
        },
        ctx,
    )
    .unwrap();
    let active = rehydrate(None, &started);
    assert_eq!(active.active_scopes.len(), 2);

    // Set a local variable on the inner scope to verify scoped shadowing.
    let inner_scope_id = active
        .active_scopes
        .iter()
        .find(|(_, s)| s.scope_node_id.as_str() == "inner")
        .map(|(id, _)| id.clone())
        .unwrap();
    let set_var = decide(
        &def,
        &active,
        &Command::SetVariables {
            scope_instance_id: Some(inner_scope_id.clone()),
            variables: BTreeMap::from([("local_flag".into(), WorkflowValue::Boolean(true))]),
            local: true,
            occurred_at_epoch_ms: 2,
        },
        ctx,
    )
    .unwrap();
    let with_local = rehydrate(Some(active), &set_var);
    assert!(!with_local.variables.contains_key("local_flag"));
    assert_eq!(
        with_local
            .resolve_scoped_variables(Some(&inner_scope_id))
            .get("local_flag"),
        Some(&WorkflowValue::Boolean(true))
    );

    let triggered = decide(
        &def,
        &with_local,
        &Command::TriggerBoundaryEvent {
            boundary_event_id: timeout,
            occurred_at_epoch_ms: 3,
        },
        ctx,
    )
    .unwrap();
    assert!(triggered
        .iter()
        .any(|e| matches!(e, DomainEvent::UserTaskCancelled { node_id, .. } if node_id == &review)));
    let cancelled_scopes: Vec<_> = triggered
        .iter()
        .filter_map(|e| match e {
            DomainEvent::ScopeCancelled { scope_node_id, .. } => Some(scope_node_id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(cancelled_scopes, vec!["inner", "outer"]);

    let after = rehydrate(Some(with_local), &triggered);
    assert!(after.active_scopes.is_empty());
    assert_eq!(after.active_tokens, BTreeMap::from([(escalated, 1)]));
}

#[test]
#[allow(clippy::too_many_lines)]
fn call_activity_spawns_child_maps_io_and_propagates_error() {
    let start = id(NodeId::new, "start");
    let call = id(NodeId::new, "call-payment");
    let fallback = id(NodeId::new, "fallback");
    let end = id(NodeId::new, "end");
    let err_boundary = id(NodeId::new, "payment-error");

    let def = WorkflowDefinition::new_with_execution_contracts(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "parent"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        [
            (start, Node::Start { next: call.clone() }),
            (
                call.clone(),
                Node::CallActivity {
                    called_workflow: id(WorkflowType::new, "payment"),
                    called_version: Some(id(WorkflowVersion::new, "2")),
                    input_mappings: vec![VariableMapping {
                        target_variable: "charge".into(),
                        source_expr: FeelExpr::PathRef(vec!["amount".into()]),
                    }],
                    output_mappings: vec![VariableMapping {
                        target_variable: "receipt_id".into(),
                        source_expr: FeelExpr::PathRef(vec!["tx_id".into()]),
                    }],
                    next: end.clone(),
                },
            ),
            (
                fallback.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "manual-fallback"),
                    next: end.clone(),
                },
            ),
            (end, Node::End),
        ],
        std::iter::empty(),
        WorkflowExecutionContracts {
            boundary_events: vec![(
                call.clone(),
                BoundaryEventDefinition {
                    id: err_boundary,
                    cancel_activity: true,
                    target: fallback.clone(),
                    trigger: BoundaryTrigger::Error {
                        error_ref: Some("DECLINED".into()),
                    },
                },
            )],
            compilation_profile: CompilationProfile::Standard,
            ..WorkflowExecutionContracts::default()
        },
    )
    .unwrap();
    let cfg = configuration(16);
    let init_vars = BTreeMap::from([("amount".into(), WorkflowValue::Integer(250))]);
    let started = decide(
        &def,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 1,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &init_vars,
        },
    )
    .unwrap();
    let child_id = started
        .iter()
        .find_map(|e| match e {
            DomainEvent::ChildWorkflowRequested {
                child_instance_id,
                input_variables,
                ..
            } => {
                assert_eq!(input_variables.get("charge"), Some(&WorkflowValue::Integer(250)));
                Some(child_instance_id.clone())
            }
            _ => None,
        })
        .expect("call activity must request child workflow");
    let active = rehydrate(None, &started);
    assert!(active.active_child_workflows.contains_key(&call));

    // Happy path completion with output mapping
    let empty = BTreeMap::new();
    let ok_events = decide(
        &def,
        &active,
        &Command::CompleteCallActivity {
            node_id: call.clone(),
            child_instance_id: child_id.clone(),
            outputs: BTreeMap::from([("tx_id".into(), WorkflowValue::String("TX-99".into()))]),
            error_code: None,
            occurred_at_epoch_ms: 2,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &empty,
        },
    )
    .unwrap();
    let completed = rehydrate(Some(active.clone()), &ok_events);
    assert_eq!(completed.lifecycle, Lifecycle::Completed);
    assert_eq!(
        completed.variables.get("receipt_id"),
        Some(&WorkflowValue::String("TX-99".into()))
    );

    // Error propagation path into error boundary
    let err_events = decide(
        &def,
        &active,
        &Command::CompleteCallActivity {
            node_id: call,
            child_instance_id: child_id,
            outputs: BTreeMap::new(),
            error_code: Some("DECLINED".into()),
            occurred_at_epoch_ms: 3,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &empty,
        },
    )
    .unwrap();
    let errored = rehydrate(Some(active), &err_events);
    assert_eq!(errored.active_tokens, BTreeMap::from([(fallback, 1)]));
}

#[test]
#[allow(clippy::too_many_lines)]
fn standard_profile_supports_bounded_loops_and_unstructured_inclusive_join() {
    // 1. Bounded loop with XOR merge + back-edge
    let start = id(NodeId::new, "start");
    let merge = id(NodeId::new, "merge");
    let step = id(NodeId::new, "step");
    let check = id(NodeId::new, "check");
    let end = id(NodeId::new, "end");
    let loop_def = WorkflowDefinition::new_with_execution_contracts(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "loop-flow"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        [
            (start, Node::Start { next: merge.clone() }),
            (
                merge.clone(),
                Node::ExclusiveGateway {
                    transitions: vec![GuardedTransition {
                        target: step.clone(),
                        guard: None,
                        expression: None,
                        feel_expression: None,
                    }],
                    coverage: None,
                },
            ),
            (
                step.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "retryable"),
                    next: check.clone(),
                },
            ),
            (
                check,
                Node::ExclusiveGateway {
                    transitions: vec![
                        GuardedTransition {
                            target: merge,
                            guard: Some(GuardExpression {
                                variable: "done".into(),
                                operator: ComparisonOperator::Equal,
                                literal: WorkflowValue::Boolean(false),
                            }),
                            expression: None,
                            feel_expression: None,
                        },
                        GuardedTransition {
                            target: end.clone(),
                            guard: None,
                            expression: None,
                            feel_expression: None,
                        },
                    ],
                    coverage: None,
                },
            ),
            (end, Node::End),
        ],
        std::iter::empty(),
        WorkflowExecutionContracts {
            compilation_profile: CompilationProfile::Standard,
            ..WorkflowExecutionContracts::default()
        },
    )
    .unwrap();
    let cfg = configuration(16);
    let empty = BTreeMap::new();
    let ctx = DecisionContext {
        configuration: &cfg,
        variables: &empty,
    };
    let e1 = decide(
        &loop_def,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 1,
        },
        ctx,
    )
    .unwrap();
    let mut s = rehydrate(None, &e1);
    let e2 = decide(
        &loop_def,
        &s,
        &Command::CompleteServiceTask {
            node_id: step.clone(),
            outputs: BTreeMap::from([("done".into(), WorkflowValue::Boolean(false))]),
            occurred_at_epoch_ms: 2,
        },
        ctx,
    )
    .unwrap();
    s = rehydrate(Some(s), &e2);
    assert_eq!(s.active_tokens.get(&step), Some(&1));
    let e3 = decide(
        &loop_def,
        &s,
        &Command::CompleteServiceTask {
            node_id: step,
            outputs: BTreeMap::from([("done".into(), WorkflowValue::Boolean(true))]),
            occurred_at_epoch_ms: 3,
        },
        ctx,
    )
    .unwrap();
    s = rehydrate(Some(s), &e3);
    assert_eq!(s.lifecycle, Lifecycle::Completed);

    // 2. Unstructured Inclusive Join activated by deferred EvaluateInactiveJoins
    let s2_start = id(NodeId::new, "start");
    let split = id(NodeId::new, "or-split");
    let a = id(NodeId::new, "branch-a");
    let b = id(NodeId::new, "branch-b");
    let join = id(NodeId::new, "or-join");
    let s2_end = id(NodeId::new, "end");
    let or_def = WorkflowDefinition::new_with_execution_contracts(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "or-unstructured"),
        id(WorkflowVersion::new, "1"),
        s2_start.clone(),
        [
            (s2_start, Node::Start { next: split.clone() }),
            (
                split,
                Node::InclusiveSplit {
                    transitions: vec![
                        GuardedTransition {
                            target: a.clone(),
                            guard: Some(GuardExpression {
                                variable: "a".into(),
                                operator: ComparisonOperator::Equal,
                                literal: WorkflowValue::Boolean(true),
                            }),
                            expression: None,
                            feel_expression: None,
                        },
                        GuardedTransition {
                            target: b.clone(),
                            guard: Some(GuardExpression {
                                variable: "b".into(),
                                operator: ComparisonOperator::Equal,
                                literal: WorkflowValue::Boolean(true),
                            }),
                            expression: None,
                            feel_expression: None,
                        },
                    ],
                    coverage: None,
                    join: None,
                },
            ),
            (
                a.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "ta"),
                    next: join.clone(),
                },
            ),
            (
                b.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "tb"),
                    next: join.clone(),
                },
            ),
            (
                join,
                Node::InclusiveJoin {
                    split: None,
                    next: s2_end.clone(),
                },
            ),
            (s2_end, Node::End),
        ],
        std::iter::empty(),
        WorkflowExecutionContracts {
            compilation_profile: CompilationProfile::Standard,
            ..WorkflowExecutionContracts::default()
        },
    )
    .unwrap();
    let vars = BTreeMap::from([
        ("a".into(), WorkflowValue::Boolean(true)),
        ("b".into(), WorkflowValue::Boolean(true)),
    ]);
    let ev1 = decide(
        &or_def,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 1,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &vars,
        },
    )
    .unwrap();
    let st1 = rehydrate(None, &ev1);
    // Complete branch A: branch B can still reach or-join, so join must NOT fire yet.
    let ev2 = decide(
        &or_def,
        &st1,
        &Command::CompleteServiceTask {
            node_id: a,
            outputs: BTreeMap::new(),
            occurred_at_epoch_ms: 2,
        },
        ctx,
    )
    .unwrap();
    let st2 = rehydrate(Some(st1), &ev2);
    assert!(!matches!(st2.lifecycle, Lifecycle::Completed));
    // Complete branch B: no remaining active node can reach or-join -> deferred join fires!
    let ev3 = decide(
        &or_def,
        &st2,
        &Command::CompleteServiceTask {
            node_id: b,
            outputs: BTreeMap::new(),
            occurred_at_epoch_ms: 3,
        },
        ctx,
    )
    .unwrap();
    let st3 = rehydrate(Some(st2), &ev3);
    assert_eq!(st3.lifecycle, Lifecycle::Completed);
}

#[test]
#[allow(clippy::too_many_lines)]
fn lifecycle_suspend_resume_cancel_and_feel_evaluator() {
    let def = definition();
    let cfg = configuration(16);
    let empty = BTreeMap::new();
    let ctx = DecisionContext {
        configuration: &cfg,
        variables: &empty,
    };
    let started = decide(
        &def,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 1,
        },
        ctx,
    )
    .unwrap();
    let active = rehydrate(None, &started);
    let susp_ev = decide(
        &def,
        &active,
        &Command::SuspendWorkflow {
            reason: "maintenance".into(),
            occurred_at_epoch_ms: 2,
        },
        ctx,
    )
    .unwrap();
    let suspended = rehydrate(Some(active), &susp_ev);
    assert_eq!(
        decide(
            &def,
            &suspended,
            &Command::CompleteServiceTask {
                node_id: id(NodeId::new, "task"),
                outputs: BTreeMap::new(),
                occurred_at_epoch_ms: 3,
            },
            ctx,
        ),
        Err(DomainError::WorkflowSuspended)
    );
    let resume_ev = decide(
        &def,
        &suspended,
        &Command::ResumeWorkflow {
            occurred_at_epoch_ms: 4,
        },
        ctx,
    )
    .unwrap();
    let resumed = rehydrate(Some(suspended), &resume_ev);
    let cancel_ev = decide(
        &def,
        &resumed,
        &Command::CancelWorkflow {
            reason: "user-aborted".into(),
            occurred_at_epoch_ms: 5,
        },
        ctx,
    )
    .unwrap();
    let cancelled = rehydrate(Some(resumed), &cancel_ev);
    assert_eq!(cancelled.lifecycle, Lifecycle::Cancelled);
    assert_eq!(
        decide(
            &def,
            &cancelled,
            &Command::ResumeWorkflow {
                occurred_at_epoch_ms: 6,
            },
            ctx,
        ),
        Err(DomainError::AlreadyCancelled)
    );

    // FEEL subset evaluation: nested map path, decimal arithmetic, `in`, and step limit.
    let vars = BTreeMap::from([(
        "order".into(),
        WorkflowValue::Map(BTreeMap::from([
            ("total".into(), WorkflowValue::decimal("1050.50".into()).unwrap()),
            ("tier".into(), WorkflowValue::String("VIP".into())),
        ])),
    )]);
    let expr = FeelExpr::Binary {
        operator: crate::FeelBinaryOperator::And,
        left: Box::new(FeelExpr::Binary {
            operator: crate::FeelBinaryOperator::Gt,
            left: Box::new(FeelExpr::PathRef(vec!["order".into(), "total".into()])),
            right: Box::new(FeelExpr::Literal(WorkflowValue::decimal("1000.00".into()).unwrap())),
        }),
        right: Box::new(FeelExpr::Binary {
            operator: crate::FeelBinaryOperator::In,
            left: Box::new(FeelExpr::PathRef(vec!["order".into(), "tier".into()])),
            right: Box::new(FeelExpr::List(vec![
                FeelExpr::Literal(WorkflowValue::String("GOLD".into())),
                FeelExpr::Literal(WorkflowValue::String("VIP".into())),
            ])),
        }),
    };
    assert_eq!(eval_feel_bool(&expr, &vars, 64), Ok(true));
    assert_eq!(
        eval_feel_bool(&expr, &vars, 2),
        Err(DomainError::ExpressionStepLimitExceeded)
    );
    assert_eq!(WorkflowValue::float(f64::NAN), Err(DomainError::NonFiniteFloat));
}

#[test]
fn terminate_end_event_cancels_sibling_parallel_branches_and_completes() {
    let start = id(NodeId::new, "start");
    let split = id(NodeId::new, "split");
    let join = id(NodeId::new, "join");
    let fast = id(NodeId::new, "fast");
    let slow = id(NodeId::new, "slow");
    let term_end = id(NodeId::new, "term-end");
    let end = id(NodeId::new, "end");
    let def = WorkflowDefinition::new(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "terminate-test"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        [
            (start, Node::Start { next: split.clone() }),
            (
                split.clone(),
                Node::ParallelSplit {
                    targets: vec![fast.clone(), slow.clone()],
                    join: join.clone(),
                },
            ),
            (
                fast.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "fast"),
                    next: term_end.clone(),
                },
            ),
            (
                slow.clone(),
                Node::UserTask {
                    task_type: id(TaskType::new, "slow"),
                    assignment_policy_ref: "ops".into(),
                    form_key: None,
                    result_variable: "slow_dec".into(),
                    next: join.clone(),
                },
            ),
            (
                term_end,
                Node::TypedEnd {
                    kind: EndEventKind::Terminate,
                    code: None,
                    terminate_all: true,
                },
            ),
            (join, Node::ParallelJoin { split, next: end.clone() }),
            (end, Node::End),
        ],
    )
    .unwrap();
    let cfg = configuration(32);
    let empty = BTreeMap::new();
    let ctx = DecisionContext {
        configuration: &cfg,
        variables: &empty,
    };
    let started = decide(
        &def,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 1,
        },
        ctx,
    )
    .unwrap();
    let state = rehydrate(None, &started);
    assert!(state.active_tokens.contains_key(&fast));
    assert!(state.active_tokens.contains_key(&slow));

    let completed = decide(
        &def,
        &state,
        &Command::CompleteServiceTask {
            node_id: fast,
            outputs: BTreeMap::new(),
            occurred_at_epoch_ms: 2,
        },
        ctx,
    )
    .unwrap();
    assert!(completed.iter().any(|e| matches!(
        e,
        DomainEvent::UserTaskCancelled { node_id, .. } if node_id == &slow
    )));
    assert!(matches!(
        completed.last(),
        Some(DomainEvent::WorkflowCompleted { .. })
    ));
    let final_state = rehydrate(Some(state), &completed);
    assert_eq!(final_state.lifecycle, Lifecycle::Completed);
    assert!(final_state.active_tokens.is_empty());
    assert!(final_state.pending_gateway_joins.is_empty());
}

#[test]
#[allow(clippy::too_many_lines)]
fn event_based_gateway_disarms_losing_branch_and_advances_winner() {
    let start = id(NodeId::new, "start");
    let ebg = id(NodeId::new, "wait-choice");
    let msg_catch = id(NodeId::new, "catch-paid");
    let timer_catch = id(NodeId::new, "catch-timeout");
    let fulfill = id(NodeId::new, "fulfill");
    let expire = id(NodeId::new, "expire");
    let end = id(NodeId::new, "end");
    let def = WorkflowDefinition::new(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "ebg-test"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        [
            (start, Node::Start { next: ebg.clone() }),
            (
                ebg,
                Node::EventBasedGateway {
                    branches: vec![
                        EventBasedGatewayBranch {
                            catch_node_id: msg_catch.clone(),
                            trigger: BoundaryTrigger::Message {
                                message_ref: "payment_received".into(),
                            },
                            target: fulfill.clone(),
                        },
                        EventBasedGatewayBranch {
                            catch_node_id: timer_catch.clone(),
                            trigger: BoundaryTrigger::Timer {
                                kind: BoundaryTimerKind::Duration,
                                expression: "PT1H".into(),
                            },
                            target: expire.clone(),
                        },
                    ],
                },
            ),
            (
                fulfill.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "fulfill"),
                    next: end.clone(),
                },
            ),
            (
                expire,
                Node::ServiceTask {
                    task_type: id(TaskType::new, "expire"),
                    next: end.clone(),
                },
            ),
            (end, Node::End),
        ],
    )
    .unwrap();
    let cfg = configuration(32);
    let empty = BTreeMap::new();
    let ctx = DecisionContext {
        configuration: &cfg,
        variables: &empty,
    };
    let started = decide(
        &def,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 10,
        },
        ctx,
    )
    .unwrap();
    let state = rehydrate(None, &started);
    assert!(state.active_boundary_subscriptions.contains_key(&msg_catch));
    assert!(
        state
            .active_boundary_subscriptions
            .contains_key(&timer_catch)
    );

    let triggered = decide(
        &def,
        &state,
        &Command::TriggerBoundaryEvent {
            boundary_event_id: msg_catch,
            occurred_at_epoch_ms: 20,
        },
        ctx,
    )
    .unwrap();
    let after = rehydrate(Some(state), &triggered);
    assert!(after.active_boundary_subscriptions.is_empty());
    assert!(after.active_tokens.contains_key(&fulfill));
    assert_eq!(
        decide(
            &def,
            &after,
            &Command::TriggerBoundaryEvent {
                boundary_event_id: timer_catch,
                occurred_at_epoch_ms: 30,
            },
            ctx,
        ),
        Err(DomainError::BoundaryEventNotArmed(id(
            NodeId::new,
            "catch-timeout"
        )))
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn event_subprocess_and_conditional_catch_react_deterministically() {
    let start = id(NodeId::new, "start");
    let wait_cond = id(NodeId::new, "wait-cond");
    let manual = id(NodeId::new, "manual-step");
    let work = id(NodeId::new, "work");
    let end = id(NodeId::new, "end");
    let ev_sub = id(NodeId::new, "cancel-handler");
    let ev_start = id(NodeId::new, "ev-start");
    let ev_task = id(NodeId::new, "ev-cleanup");
    let ev_end = id(NodeId::new, "ev-end");
    let child_meta = |owner: NodeId| NodeExecutionMetadata {
        owner_scope_id: Some(owner),
        ..NodeExecutionMetadata::default()
    };
    let cond_expr = FeelExpr::Binary {
        operator: crate::FeelBinaryOperator::Eq,
        left: Box::new(FeelExpr::PathRef(vec!["ready".into()])),
        right: Box::new(FeelExpr::Literal(WorkflowValue::Boolean(true))),
    };
    let def = WorkflowDefinition::new_with_execution_contracts(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "event-sub-cond"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        [
            (
                start,
                Node::Start {
                    next: wait_cond.clone(),
                },
            ),
            (
                wait_cond.clone(),
                Node::IntermediateCatchEvent {
                    trigger: BoundaryTrigger::Conditional {
                        expression: "ready = true".into(),
                    },
                    next: manual.clone(),
                },
            ),
            (manual, Node::ManualTask { next: work.clone() }),
            (
                work.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "work"),
                    next: end.clone(),
                },
            ),
            (end, Node::End),
            (
                ev_sub.clone(),
                Node::EventSubProcess {
                    start: ev_start.clone(),
                    end: ev_end.clone(),
                    interrupt_parent_scope: true,
                    trigger: BoundaryTrigger::Signal {
                        signal_ref: "emergency_stop".into(),
                    },
                },
            ),
            (
                ev_start.clone(),
                Node::Start {
                    next: ev_task.clone(),
                },
            ),
            (
                ev_task.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "cleanup"),
                    next: ev_end.clone(),
                },
            ),
            (ev_end.clone(), Node::End),
        ],
        std::iter::empty(),
        WorkflowExecutionContracts {
            node_metadata: vec![
                (ev_start, child_meta(ev_sub.clone())),
                (ev_task.clone(), child_meta(ev_sub.clone())),
                (ev_end, child_meta(ev_sub.clone())),
            ],
            conditional_triggers: BTreeMap::from([(wait_cond.clone(), cond_expr)]),
            ..WorkflowExecutionContracts::default()
        },
    )
    .unwrap();
    let cfg = configuration(32);
    let init = BTreeMap::from([("ready".into(), WorkflowValue::Boolean(false))]);
    let started = decide(
        &def,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 1,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &init,
        },
    )
    .unwrap();
    let state = rehydrate(None, &started);
    assert!(state.active_boundary_subscriptions.contains_key(&wait_cond));
    assert!(state.active_boundary_subscriptions.contains_key(&ev_sub));

    let empty = BTreeMap::new();
    let ctx = DecisionContext {
        configuration: &cfg,
        variables: &empty,
    };
    let var_ev = decide(
        &def,
        &state,
        &Command::SetVariables {
            scope_instance_id: None,
            variables: BTreeMap::from([("ready".into(), WorkflowValue::Boolean(true))]),
            local: false,
            occurred_at_epoch_ms: 2,
        },
        ctx,
    )
    .unwrap();
    let state = rehydrate(Some(state), &var_ev);
    assert!(!state.active_boundary_subscriptions.contains_key(&wait_cond));
    assert!(state.active_tokens.contains_key(&work));

    let trig_ev = decide(
        &def,
        &state,
        &Command::TriggerBoundaryEvent {
            boundary_event_id: ev_sub,
            occurred_at_epoch_ms: 3,
        },
        ctx,
    )
    .unwrap();
    let state = rehydrate(Some(state), &trig_ev);
    assert!(!state.active_tokens.contains_key(&work));
    assert!(state.active_tokens.contains_key(&ev_task));

    let done_ev = decide(
        &def,
        &state,
        &Command::CompleteServiceTask {
            node_id: ev_task,
            outputs: BTreeMap::new(),
            occurred_at_epoch_ms: 4,
        },
        ctx,
    )
    .unwrap();
    let final_state = rehydrate(Some(state), &done_ev);
    assert_eq!(final_state.lifecycle, Lifecycle::Completed);
}

#[test]
#[allow(clippy::too_many_lines)]
fn dmn_collect_multi_instance_aggregation_and_lifecycle_listeners_work() {
    let start = id(NodeId::new, "start");
    let decide_node = id(NodeId::new, "score-table");
    let mi_node = id(NodeId::new, "review-items");
    let end = id(NodeId::new, "end");
    let table = DecisionTable {
        id: "risk-points".into(),
        hit_policy: HitPolicy::Collect(CollectOperator::Sum),
        inputs: vec![DecisionInput {
            name: "tier".into(),
            value_type: WorkflowValueType::String,
        }],
        outputs: vec![DecisionOutput {
            name: "score".into(),
            value_type: WorkflowValueType::Integer,
        }],
        rules: vec![
            DecisionRule {
                id: "r1".into(),
                input_tests: vec![UnaryTest::Any],
                output_values: vec![WorkflowValue::Integer(10)],
            },
            DecisionRule {
                id: "r2".into(),
                input_tests: vec![UnaryTest::Equal(WorkflowValue::String("GOLD".into()))],
                output_values: vec![WorkflowValue::Integer(25)],
            },
        ],
    };
    let def = WorkflowDefinition::new_with_execution_contracts(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "collect-agg-listener"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        [
            (
                start,
                Node::Start {
                    next: decide_node.clone(),
                },
            ),
            (
                decide_node,
                Node::DecisionTask {
                    decision_table_id: "risk-points".into(),
                    next: mi_node.clone(),
                },
            ),
            (
                mi_node.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "review-item"),
                    next: end.clone(),
                },
            ),
            (end, Node::End),
        ],
        [table],
        WorkflowExecutionContracts {
            node_metadata: vec![(
                mi_node.clone(),
                NodeExecutionMetadata {
                    multi_instance: Some(MultiInstanceDefinition {
                        mode: MultiInstanceMode::Parallel,
                        collection_expression: None,
                        item_variable: None,
                        cardinality_expression: Some("2".into()),
                        max_parallelism: Some(2),
                        completion_condition: None,
                        completion_feel_expression: None,
                        aggregations: vec![VariableAggregation {
                            target_variable: "approvals".into(),
                            source_variable: Some("verdict".into()),
                            fields: Vec::new(),
                        }],
                    }),
                    listeners: vec![
                        LifecycleListener {
                            event: ListenerEvent::NodeStart,
                            implementation_ref: "audit-start".into(),
                            implementation_version: "1".into(),
                        },
                        LifecycleListener {
                            event: ListenerEvent::NodeEnd,
                            implementation_ref: "audit-end".into(),
                            implementation_version: "1".into(),
                        },
                    ],
                    ..NodeExecutionMetadata::default()
                },
            )],
            process_listeners: vec![
                LifecycleListener {
                    event: ListenerEvent::ProcessStart,
                    implementation_ref: "proc-start".into(),
                    implementation_version: "1".into(),
                },
                LifecycleListener {
                    event: ListenerEvent::ProcessEnd,
                    implementation_ref: "proc-end".into(),
                    implementation_version: "1".into(),
                },
            ],
            ..WorkflowExecutionContracts::default()
        },
    )
    .unwrap();
    let cfg = configuration(32);
    let init = BTreeMap::from([("tier".into(), WorkflowValue::String("GOLD".into()))]);
    let started = decide(
        &def,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 1,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &init,
        },
    )
    .unwrap();
    assert!(started.iter().any(|e| matches!(
        e,
        DomainEvent::LifecycleListenerTriggered {
            node_id: None,
            event_kind: ListenerEvent::ProcessStart,
            listener_ref,
            ..
        } if listener_ref == "proc-start"
    )));
    assert!(started.iter().any(|e| matches!(
        e,
        DomainEvent::LifecycleListenerTriggered {
            node_id: Some(n),
            event_kind: ListenerEvent::NodeStart,
            listener_ref,
            ..
        } if n == &mi_node && listener_ref == "audit-start"
    )));
    let state = rehydrate(None, &started);
    assert_eq!(state.variables.get("score"), Some(&WorkflowValue::Integer(35)));

    let empty = BTreeMap::new();
    let ctx = DecisionContext {
        configuration: &cfg,
        variables: &empty,
    };
    let ev0 = decide(
        &def,
        &state,
        &Command::CompleteMultiInstanceIteration {
            node_id: mi_node.clone(),
            iteration: 0,
            outputs: BTreeMap::from([(
                "verdict".into(),
                WorkflowValue::String("approved".into()),
            )]),
            occurred_at_epoch_ms: 2,
        },
        ctx,
    )
    .unwrap();
    let state = rehydrate(Some(state), &ev0);
    let ev1 = decide(
        &def,
        &state,
        &Command::CompleteMultiInstanceIteration {
            node_id: mi_node.clone(),
            iteration: 1,
            outputs: BTreeMap::from([(
                "verdict".into(),
                WorkflowValue::String("approved-with-note".into()),
            )]),
            occurred_at_epoch_ms: 3,
        },
        ctx,
    )
    .unwrap();
    assert!(ev1.iter().any(|e| matches!(
        e,
        DomainEvent::LifecycleListenerTriggered {
            node_id: Some(n),
            event_kind: ListenerEvent::NodeEnd,
            listener_ref,
            ..
        } if n == &mi_node && listener_ref == "audit-end"
    )));
    assert!(ev1.iter().any(|e| matches!(
        e,
        DomainEvent::LifecycleListenerTriggered {
            node_id: None,
            event_kind: ListenerEvent::ProcessEnd,
            listener_ref,
            ..
        } if listener_ref == "proc-end"
    )));
    let final_state = rehydrate(Some(state), &ev1);
    assert_eq!(final_state.lifecycle, Lifecycle::Completed);
    assert_eq!(
        final_state.variables.get("approvals"),
        Some(&WorkflowValue::List(vec![
            WorkflowValue::String("approved".into()),
            WorkflowValue::String("approved-with-note".into()),
        ]))
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn intermediate_throw_signal_delivers_locally_and_escalation_propagates() {
    let start = id(NodeId::new, "start");
    let sub = id(NodeId::new, "sub");
    let sub_start = id(NodeId::new, "sub-start");
    let throw_esc = id(NodeId::new, "throw-esc");
    let throw_sig = id(NodeId::new, "throw-sig");
    let sub_end = id(NodeId::new, "sub-end");
    let esc_boundary = id(NodeId::new, "esc-bound");
    let esc_task = id(NodeId::new, "esc-task");
    let end = id(NodeId::new, "end");
    let sig_sub = id(NodeId::new, "sig-handler");
    let sig_start = id(NodeId::new, "sig-start");
    let sig_end = id(NodeId::new, "sig-end");
    let child_meta = |owner: NodeId| NodeExecutionMetadata {
        owner_scope_id: Some(owner),
        ..NodeExecutionMetadata::default()
    };
    let def = WorkflowDefinition::new_with_execution_contracts(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "throw-esc-sig"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        [
            (start, Node::Start { next: sub.clone() }),
            (
                sub.clone(),
                Node::SubProcess {
                    start: sub_start.clone(),
                    end: sub_end.clone(),
                    next: end.clone(),
                },
            ),
            (
                sub_start.clone(),
                Node::Start {
                    next: throw_esc.clone(),
                },
            ),
            (
                throw_esc.clone(),
                Node::IntermediateThrowEvent {
                    trigger: ThrowEventTrigger::Escalation {
                        escalation_ref: "SLA_WARN".into(),
                    },
                    next: throw_sig.clone(),
                },
            ),
            (
                throw_sig.clone(),
                Node::IntermediateThrowEvent {
                    trigger: ThrowEventTrigger::Signal {
                        signal_ref: "NOTIFY_AUDIT".into(),
                    },
                    next: sub_end.clone(),
                },
            ),
            (sub_end.clone(), Node::End),
            (
                esc_task.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "notify-manager"),
                    next: end.clone(),
                },
            ),
            (end, Node::End),
            (
                sig_sub.clone(),
                Node::EventSubProcess {
                    start: sig_start.clone(),
                    end: sig_end.clone(),
                    interrupt_parent_scope: false,
                    trigger: BoundaryTrigger::Signal {
                        signal_ref: "NOTIFY_AUDIT".into(),
                    },
                },
            ),
            (
                sig_start.clone(),
                Node::Start {
                    next: sig_end.clone(),
                },
            ),
            (sig_end.clone(), Node::End),
        ],
        std::iter::empty(),
        WorkflowExecutionContracts {
            boundary_events: vec![(
                sub.clone(),
                BoundaryEventDefinition {
                    id: esc_boundary,
                    cancel_activity: false,
                    target: esc_task.clone(),
                    trigger: BoundaryTrigger::Escalation {
                        escalation_ref: Some("SLA_WARN".into()),
                    },
                },
            )],
            node_metadata: vec![
                (sub_start, child_meta(sub.clone())),
                (throw_esc, child_meta(sub.clone())),
                (throw_sig, child_meta(sub.clone())),
                (sub_end, child_meta(sub)),
                (sig_start, child_meta(sig_sub.clone())),
                (sig_end, child_meta(sig_sub)),
            ],
            ..WorkflowExecutionContracts::default()
        },
    )
    .unwrap();
    let cfg = configuration(64);
    let empty = BTreeMap::new();
    let ctx = DecisionContext {
        configuration: &cfg,
        variables: &empty,
    };
    let started = decide(
        &def,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 1,
        },
        ctx,
    )
    .unwrap();
    assert!(started.iter().any(|e| matches!(
        e,
        DomainEvent::EscalationPropagated { escalation_code, .. } if escalation_code == "SLA_WARN"
    )));
    assert!(started.iter().any(|e| matches!(
        e,
        DomainEvent::SignalBroadcasted { signal_ref, .. } if signal_ref == "NOTIFY_AUDIT"
    )));
    let state = rehydrate(None, &started);
    // Non-interrupting escalation spawned `esc_task` while main flow & non-interrupting signal event-sub completed.
    assert!(state.active_tokens.contains_key(&esc_task));
    let done = decide(
        &def,
        &state,
        &Command::CompleteServiceTask {
            node_id: esc_task,
            outputs: BTreeMap::new(),
            occurred_at_epoch_ms: 2,
        },
        ctx,
    )
    .unwrap();
    let final_state = rehydrate(Some(state), &done);
    assert_eq!(final_state.lifecycle, Lifecycle::Completed);
}

#[test]
fn process_instance_migration_remaps_active_work_boundaries_and_replays_deterministically() {
    let start = id(NodeId::new, "start");
    let review_v1 = id(NodeId::new, "review-v1");
    let review_v2 = id(NodeId::new, "review-v2");
    let timeout_v1 = id(NodeId::new, "timeout-v1");
    let timeout_v2 = id(NodeId::new, "timeout-v2");
    let escalate = id(NodeId::new, "escalate");
    let end = id(NodeId::new, "end");

    let source = WorkflowDefinition::new_with_execution_contracts(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "loan-approval"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        vec![
            (start.clone(), Node::Start { next: review_v1.clone() }),
            (
                review_v1.clone(),
                Node::UserTask {
                    task_type: id(TaskType::new, "review"),
                    assignment_policy_ref: "credit-team".into(),
                    form_key: Some("loan-form-v1".into()),
                    result_variable: "decision".into(),
                    next: end.clone(),
                },
            ),
            (escalate.clone(), Node::End),
            (end.clone(), Node::End),
        ],
        Vec::new(),
        WorkflowExecutionContracts {
            boundary_events: vec![(
                review_v1.clone(),
                BoundaryEventDefinition {
                    id: timeout_v1.clone(),
                    cancel_activity: true,
                    target: escalate.clone(),
                    trigger: BoundaryTrigger::Timer {
                        kind: BoundaryTimerKind::Duration,
                        expression: "PT1H".into(),
                    },
                },
            )],
            ..WorkflowExecutionContracts::default()
        },
    )
    .unwrap();

    let target = WorkflowDefinition::new_with_execution_contracts(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "loan-approval"),
        id(WorkflowVersion::new, "2"),
        start.clone(),
        vec![
            (start.clone(), Node::Start { next: review_v2.clone() }),
            (
                review_v2.clone(),
                Node::UserTask {
                    task_type: id(TaskType::new, "review-v2"),
                    assignment_policy_ref: "credit-team-v2".into(),
                    form_key: Some("loan-form-v2".into()),
                    result_variable: "decision".into(),
                    next: end.clone(),
                },
            ),
            (escalate.clone(), Node::End),
            (end.clone(), Node::End),
        ],
        Vec::new(),
        WorkflowExecutionContracts {
            boundary_events: vec![(
                review_v2.clone(),
                BoundaryEventDefinition {
                    id: timeout_v2.clone(),
                    cancel_activity: true,
                    target: escalate.clone(),
                    trigger: BoundaryTrigger::Timer {
                        kind: BoundaryTimerKind::Duration,
                        expression: "PT4H".into(),
                    },
                },
            )],
            ..WorkflowExecutionContracts::default()
        },
    )
    .unwrap();

    let cfg = configuration(32);
    let empty = BTreeMap::new();
    let start_events = decide(
        &source,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 100,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &empty,
        },
    )
    .unwrap();
    let state_v1 = rehydrate(None, &start_events);
    assert_eq!(state_v1.active_tokens.get(&review_v1), Some(&1));
    assert!(state_v1.active_boundary_subscriptions.contains_key(&timeout_v1));

    // Incompatible mapping (missing target) fails validation cleanly.
    let bad_plan = ProcessMigrationPlan {
        target_workflow_version: id(WorkflowVersion::new, "2"),
        activity_mappings: BTreeMap::new(),
        additional_variables: BTreeMap::new(),
        update_boundary_subscriptions: true,
    };
    let bad_report = validate_migration_plan(&source, &target, &state_v1, &bad_plan);
    assert!(!bad_report.valid);
    assert!(bad_report
        .issues
        .iter()
        .any(|i| i.code == "ACTIVE_NODE_MISSING_IN_TARGET"));

    // Valid migration remaps review-v1 -> review-v2, updates timer boundary, injects variable.
    let plan = ProcessMigrationPlan {
        target_workflow_version: id(WorkflowVersion::new, "2"),
        activity_mappings: BTreeMap::from([(review_v1.clone(), review_v2.clone())]),
        additional_variables: BTreeMap::from([(
            "migrated_flag".into(),
            WorkflowValue::Boolean(true),
        )]),
        update_boundary_subscriptions: true,
    };
    let report = validate_migration_plan(&source, &target, &state_v1, &plan);
    assert!(report.valid, "unexpected issues: {:?}", report.issues);

    let migration_events = decide_migration(&source, &target, &state_v1, &plan, 200).unwrap();
    assert_eq!(migration_events.len(), 1);
    let state_v2 = rehydrate(Some(state_v1.clone()), &migration_events);
    assert_eq!(
        state_v2.current_workflow_version,
        Some(id(WorkflowVersion::new, "2"))
    );
    assert_eq!(state_v2.active_tokens.get(&review_v1), None);
    assert_eq!(state_v2.active_tokens.get(&review_v2), Some(&1));
    assert!(!state_v2.active_boundary_subscriptions.contains_key(&timeout_v1));
    assert!(state_v2.active_boundary_subscriptions.contains_key(&timeout_v2));
    assert_eq!(
        state_v2.variables.get("migrated_flag"),
        Some(&WorkflowValue::Boolean(true))
    );

    // Completing review-v2 under target definition finishes cleanly.
    let complete_events = decide(
        &target,
        &state_v2,
        &Command::CompleteUserTask {
            node_id: review_v2,
            decision: "approved".into(),
            form_version_id: "loan-form-v2".into(),
            outputs: BTreeMap::new(),
            occurred_at_epoch_ms: 300,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &empty,
        },
    )
    .unwrap();
    let final_state = rehydrate(Some(state_v2), &complete_events);
    assert_eq!(final_state.lifecycle, Lifecycle::Completed);

    // Full replay from event 1 through migration produces identical state.
    let mut all_events = start_events;
    all_events.extend(migration_events);
    all_events.extend(complete_events);
    assert_eq!(rehydrate(None, &all_events), final_state);
}

#[test]
fn transaction_cancel_end_compensates_completed_activities_in_reverse_and_routes_to_cancel_boundary() {
    let start = id(NodeId::new, "start");
    let tx = id(NodeId::new, "tx-booking");
    let tx_start = id(NodeId::new, "tx-start");
    let step1 = id(NodeId::new, "reserve-flight");
    let step2 = id(NodeId::new, "reserve-hotel");
    let tx_cancel_end = id(NodeId::new, "tx-cancel-end");
    let cancel_boundary = id(NodeId::new, "tx-cancel-boundary");
    let cancelled_end = id(NodeId::new, "cancelled-end");
    let normal_end = id(NodeId::new, "normal-end");

    let def = WorkflowDefinition::new_with_execution_contracts(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "travel-tx"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        vec![
            (start.clone(), Node::Start { next: tx.clone() }),
            (
                tx.clone(),
                Node::Transaction {
                    start: tx_start.clone(),
                    end: tx_cancel_end.clone(),
                    next: normal_end.clone(),
                },
            ),
            (tx_start.clone(), Node::Start { next: step1.clone() }),
            (
                step1.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "book-flight"),
                    next: step2.clone(),
                },
            ),
            (
                step2.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "book-hotel"),
                    next: tx_cancel_end.clone(),
                },
            ),
            (
                tx_cancel_end.clone(),
                Node::TypedEnd {
                    kind: EndEventKind::Cancel,
                    code: None,
                    terminate_all: false,
                },
            ),
            (cancelled_end.clone(), Node::End),
            (normal_end.clone(), Node::End),
        ],
        Vec::new(),
        WorkflowExecutionContracts {
            boundary_events: vec![(
                tx.clone(),
                BoundaryEventDefinition {
                    id: cancel_boundary.clone(),
                    cancel_activity: true,
                    target: cancelled_end.clone(),
                    trigger: BoundaryTrigger::Cancel,
                },
            )],
            node_metadata: vec![
                (
                    tx_start.clone(),
                    NodeExecutionMetadata {
                        owner_scope_id: Some(tx.clone()),
                        ..NodeExecutionMetadata::default()
                    },
                ),
                (
                    step1.clone(),
                    NodeExecutionMetadata {
                        owner_scope_id: Some(tx.clone()),
                        compensation_handler_id: Some(id(NodeId::new, "cancel-flight")),
                        ..NodeExecutionMetadata::default()
                    },
                ),
                (
                    step2.clone(),
                    NodeExecutionMetadata {
                        owner_scope_id: Some(tx.clone()),
                        compensation_handler_id: Some(id(NodeId::new, "cancel-hotel")),
                        ..NodeExecutionMetadata::default()
                    },
                ),
                (
                    tx_cancel_end.clone(),
                    NodeExecutionMetadata {
                        owner_scope_id: Some(tx.clone()),
                        ..NodeExecutionMetadata::default()
                    },
                ),
            ],
            ..WorkflowExecutionContracts::default()
        },
    )
    .unwrap();

    let cfg = configuration(64);
    let empty = BTreeMap::new();
    let e1 = decide(
        &def,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 10,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &empty,
        },
    )
    .unwrap();
    let s1 = rehydrate(None, &e1);
    let e2 = decide(
        &def,
        &s1,
        &Command::CompleteServiceTask {
            node_id: step1.clone(),
            outputs: BTreeMap::new(),
            occurred_at_epoch_ms: 20,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &empty,
        },
    )
    .unwrap();
    let s2 = rehydrate(Some(s1), &e2);
    let e3 = decide(
        &def,
        &s2,
        &Command::CompleteServiceTask {
            node_id: step2.clone(),
            outputs: BTreeMap::new(),
            occurred_at_epoch_ms: 30,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &empty,
        },
    )
    .unwrap();

    let compensated: Vec<Option<NodeId>> = e3
        .iter()
        .filter_map(|ev| match ev {
            DomainEvent::CompensationTriggered { activity_id, .. } => Some(activity_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(compensated, vec![Some(step2), Some(step1)]);
    assert!(e3.iter().any(|ev| matches!(
        ev,
        DomainEvent::TransactionCancelled {
            handled_by_boundary_event_id,
            ..
        } if handled_by_boundary_event_id == &cancel_boundary
    )));
    let s3 = rehydrate(Some(s2), &e3);
    assert_eq!(s3.lifecycle, Lifecycle::Completed);
}

#[test]
fn ad_hoc_subprocess_supports_ordering_dynamic_activation_and_feel_completion() {
    let start = id(NodeId::new, "start");
    let adhoc = id(NodeId::new, "case-adhoc");
    let act_a = id(NodeId::new, "gather-docs");
    let act_b = id(NodeId::new, "verify-kyc");
    let end = id(NodeId::new, "end");

    let cond = FeelExpr::Binary {
        operator: crate::FeelBinaryOperator::Eq,
        left: Box::new(FeelExpr::PathRef(vec!["kyc_done".into()])),
        right: Box::new(FeelExpr::Literal(WorkflowValue::Boolean(true))),
    };

    let def = WorkflowDefinition::new_with_execution_contracts(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "adhoc-case"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        vec![
            (start.clone(), Node::Start { next: adhoc.clone() }),
            (
                adhoc.clone(),
                Node::AdHocSubProcess {
                    activities: vec![act_a.clone(), act_b.clone()],
                    next: end.clone(),
                    ordering: AdHocOrdering::Sequential,
                    cancel_remaining_instances: true,
                    completion_condition: Some(cond),
                    completion_condition_text: Some("kyc_done == true".into()),
                },
            ),
            (
                act_a.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "docs"),
                    next: adhoc.clone(),
                },
            ),
            (
                act_b.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "kyc"),
                    next: adhoc.clone(),
                },
            ),
            (end.clone(), Node::End),
        ],
        Vec::new(),
        WorkflowExecutionContracts {
            node_metadata: vec![
                (
                    act_a.clone(),
                    NodeExecutionMetadata {
                        owner_scope_id: Some(adhoc.clone()),
                        ..NodeExecutionMetadata::default()
                    },
                ),
                (
                    act_b.clone(),
                    NodeExecutionMetadata {
                        owner_scope_id: Some(adhoc.clone()),
                        ..NodeExecutionMetadata::default()
                    },
                ),
            ],
            ..WorkflowExecutionContracts::default()
        },
    )
    .unwrap();

    let cfg = configuration(64);
    let init_vars = BTreeMap::from([("kyc_done".into(), WorkflowValue::Boolean(false))]);
    let e1 = decide(
        &def,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 10,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &init_vars,
        },
    )
    .unwrap();
    let s1 = rehydrate(None, &e1);
    assert!(s1.active_ad_hoc_subprocesses.contains_key(&adhoc));

    let empty = BTreeMap::new();
    let e2 = decide(
        &def,
        &s1,
        &Command::ActivateAdHocActivity {
            ad_hoc_node_id: adhoc.clone(),
            activity_node_id: act_a.clone(),
            input_variables: BTreeMap::new(),
            occurred_at_epoch_ms: 20,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &empty,
        },
    )
    .unwrap();
    let s2 = rehydrate(Some(s1), &e2);

    // Sequential ordering rejects activating act_b while act_a is still active.
    assert_eq!(
        decide(
            &def,
            &s2,
            &Command::ActivateAdHocActivity {
                ad_hoc_node_id: adhoc.clone(),
                activity_node_id: act_b.clone(),
                input_variables: BTreeMap::new(),
                occurred_at_epoch_ms: 25,
            },
            DecisionContext {
                configuration: &cfg,
                variables: &empty,
            },
        ),
        Err(DomainError::AdHocSequentialActivityInProgress(adhoc.clone()))
    );

    // Completing act_a does not satisfy kyc_done == true, so ad-hoc remains active.
    let e3 = decide(
        &def,
        &s2,
        &Command::CompleteServiceTask {
            node_id: act_a,
            outputs: BTreeMap::new(),
            occurred_at_epoch_ms: 30,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &empty,
        },
    )
    .unwrap();
    let s3 = rehydrate(Some(s2), &e3);
    assert!(s3.active_ad_hoc_subprocesses.contains_key(&adhoc));

    // Activate act_b and complete with kyc_done = true -> ad-hoc auto-completes and workflow finishes!
    let e4 = decide(
        &def,
        &s3,
        &Command::ActivateAdHocActivity {
            ad_hoc_node_id: adhoc.clone(),
            activity_node_id: act_b.clone(),
            input_variables: BTreeMap::new(),
            occurred_at_epoch_ms: 40,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &empty,
        },
    )
    .unwrap();
    let s4 = rehydrate(Some(s3), &e4);
    let e5 = decide(
        &def,
        &s4,
        &Command::CompleteServiceTask {
            node_id: act_b,
            outputs: BTreeMap::from([("kyc_done".into(), WorkflowValue::Boolean(true))]),
            occurred_at_epoch_ms: 50,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &empty,
        },
    )
    .unwrap();
    let s5 = rehydrate(Some(s4), &e5);
    assert!(!s5.active_ad_hoc_subprocesses.contains_key(&adhoc));
    assert_eq!(s5.lifecycle, Lifecycle::Completed);
}

#[test]
fn standard_loop_characteristics_supports_test_before_and_loop_maximum() {
    let start = id(NodeId::new, "start");
    let poll = id(NodeId::new, "poll-status");
    let end = id(NodeId::new, "end");

    let loop_cond = FeelExpr::Binary {
        operator: crate::FeelBinaryOperator::Eq,
        left: Box::new(FeelExpr::PathRef(vec!["ready".into()])),
        right: Box::new(FeelExpr::Literal(WorkflowValue::Boolean(false))),
    };

    let def = WorkflowDefinition::new_with_execution_contracts(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "standard-loop"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        vec![
            (start.clone(), Node::Start { next: poll.clone() }),
            (
                poll.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "poll"),
                    next: end.clone(),
                },
            ),
            (end.clone(), Node::End),
        ],
        Vec::new(),
        WorkflowExecutionContracts {
            node_metadata: vec![(
                poll.clone(),
                NodeExecutionMetadata {
                    standard_loop: Some(StandardLoopDefinition {
                        loop_condition: Some(loop_cond),
                        loop_condition_text: Some("ready == false".into()),
                        test_before: true,
                        loop_maximum: Some(3),
                    }),
                    ..NodeExecutionMetadata::default()
                },
            )],
            ..WorkflowExecutionContracts::default()
        },
    )
    .unwrap();

    let cfg = configuration(64);
    // When ready == true initially and test_before == true, skips poll completely.
    let ready_vars = BTreeMap::from([("ready".into(), WorkflowValue::Boolean(true))]);
    let skipped = decide(
        &def,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 10,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &ready_vars,
        },
    )
    .unwrap();
    assert_eq!(rehydrate(None, &skipped).lifecycle, Lifecycle::Completed);

    // When ready == false initially, loops until ready == true (or loop_maximum).
    let not_ready = BTreeMap::from([("ready".into(), WorkflowValue::Boolean(false))]);
    let e1 = decide(
        &def,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 10,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &not_ready,
        },
    )
    .unwrap();
    let s1 = rehydrate(None, &e1);
    assert_eq!(s1.active_tokens.get(&poll), Some(&1));

    // Iteration 1 completes with ready=false -> re-activates poll!
    let empty = BTreeMap::new();
    let e2 = decide(
        &def,
        &s1,
        &Command::CompleteServiceTask {
            node_id: poll.clone(),
            outputs: BTreeMap::from([("ready".into(), WorkflowValue::Boolean(false))]),
            occurred_at_epoch_ms: 20,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &empty,
        },
    )
    .unwrap();
    let s2 = rehydrate(Some(s1), &e2);
    assert_eq!(s2.active_tokens.get(&poll), Some(&1));

    // Iteration 2 completes with ready=true -> exits loop and completes workflow!
    let e3 = decide(
        &def,
        &s2,
        &Command::CompleteServiceTask {
            node_id: poll,
            outputs: BTreeMap::from([("ready".into(), WorkflowValue::Boolean(true))]),
            occurred_at_epoch_ms: 30,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &empty,
        },
    )
    .unwrap();
    let s3 = rehydrate(Some(s2), &e3);
    assert_eq!(s3.lifecycle, Lifecycle::Completed);
}

#[test]
fn concurrent_multi_instance_retains_isolated_per_iteration_scopes() {
    let start = id(NodeId::new, "start");
    let task = id(NodeId::new, "review-item");
    let end = id(NodeId::new, "end");

    let def = WorkflowDefinition::new_with_execution_contracts(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "mi-scopes"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        vec![
            (start.clone(), Node::Start { next: task.clone() }),
            (
                task.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "review"),
                    next: end.clone(),
                },
            ),
            (end.clone(), Node::End),
        ],
        Vec::new(),
        WorkflowExecutionContracts {
            node_metadata: vec![(
                task.clone(),
                NodeExecutionMetadata {
                    multi_instance: Some(MultiInstanceDefinition {
                        mode: MultiInstanceMode::Parallel,
                        collection_expression: Some("${items}".into()),
                        item_variable: Some("item".into()),
                        cardinality_expression: None,
                        max_parallelism: Some(2),
                        completion_condition: None,
                        completion_feel_expression: None,
                        aggregations: vec![VariableAggregation {
                            target_variable: "notes".into(),
                            source_variable: Some("local_note".into()),
                            fields: Vec::new(),
                        }],
                    }),
                    ..NodeExecutionMetadata::default()
                },
            )],
            ..WorkflowExecutionContracts::default()
        },
    )
    .unwrap();

    let cfg = configuration(64);
    let init = BTreeMap::from([(
        "items".into(),
        WorkflowValue::List(vec![
            WorkflowValue::String("alpha".into()),
            WorkflowValue::String("beta".into()),
        ]),
    )]);
    let e1 = decide(
        &def,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 10,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &init,
        },
    )
    .unwrap();
    let s1 = rehydrate(None, &e1);
    let mi = s1.active_multi_instances.get(&task).unwrap();
    let scope0 = mi.iteration_scopes.get(&0).unwrap().clone();
    let scope1 = mi.iteration_scopes.get(&1).unwrap().clone();
    assert_ne!(scope0, scope1);
    assert_eq!(
        s1.active_scopes.get(&scope0).unwrap().local_variables.get("item"),
        Some(&WorkflowValue::String("alpha".into()))
    );
    assert_eq!(
        s1.active_scopes.get(&scope1).unwrap().local_variables.get("item"),
        Some(&WorkflowValue::String("beta".into()))
    );

    // Write distinct local variables into each concurrent iteration scope.
    let empty = BTreeMap::new();
    let e2 = decide(
        &def,
        &s1,
        &Command::SetVariables {
            scope_instance_id: Some(scope0.clone()),
            variables: BTreeMap::from([("local_note".into(), WorkflowValue::String("note-0".into()))]),
            local: true,
            occurred_at_epoch_ms: 20,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &empty,
        },
    )
    .unwrap();
    let s2 = rehydrate(Some(s1), &e2);
    let e3 = decide(
        &def,
        &s2,
        &Command::SetVariables {
            scope_instance_id: Some(scope1.clone()),
            variables: BTreeMap::from([("local_note".into(), WorkflowValue::String("note-1".into()))]),
            local: true,
            occurred_at_epoch_ms: 25,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &empty,
        },
    )
    .unwrap();
    let s3 = rehydrate(Some(s2), &e3);
    assert_eq!(
        s3.scoped_variable_view(Some(&scope0))
            .get_variable("local_note"),
        Some(&WorkflowValue::String("note-0".into()))
    );
    assert_eq!(
        s3.scoped_variable_view(Some(&scope1))
            .get_variable("local_note"),
        Some(&WorkflowValue::String("note-1".into()))
    );

    // Complete both iterations; retained scope locals feed directly into variable aggregation!
    let e4 = decide(
        &def,
        &s3,
        &Command::CompleteMultiInstanceIteration {
            node_id: task.clone(),
            iteration: 0,
            outputs: BTreeMap::new(),
            occurred_at_epoch_ms: 30,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &empty,
        },
    )
    .unwrap();
    let s4 = rehydrate(Some(s3), &e4);
    assert!(s4.active_scopes.get(&scope0).unwrap().retained_for_compensation);

    let e5 = decide(
        &def,
        &s4,
        &Command::CompleteMultiInstanceIteration {
            node_id: task,
            iteration: 1,
            outputs: BTreeMap::new(),
            occurred_at_epoch_ms: 40,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &empty,
        },
    )
    .unwrap();
    let s5 = rehydrate(Some(s4), &e5);
    assert_eq!(s5.lifecycle, Lifecycle::Completed);
    assert_eq!(
        s5.variables.get("notes"),
        Some(&WorkflowValue::List(vec![
            WorkflowValue::String("note-0".into()),
            WorkflowValue::String("note-1".into()),
        ]))
    );
}

#[test]
fn migration_rejects_cross_project_target_and_accepts_same_project() {
    let start = id(NodeId::new, "start");
    let task = id(NodeId::new, "review");
    let end = id(NodeId::new, "end");
    let nodes = vec![
        (start.clone(), Node::Start { next: task.clone() }),
        (
            task.clone(),
            Node::ServiceTask {
                task_type: id(TaskType::new, "review-svc"),
                next: end.clone(),
            },
        ),
        (end, Node::End),
    ];
    let source = WorkflowDefinition::new(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "loan"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        nodes.clone(),
    )
    .unwrap()
    .with_project_id(id(crate::ProjectId::new, "proj-sme"));

    let target_wrong_project = WorkflowDefinition::new(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "loan"),
        id(WorkflowVersion::new, "2"),
        start.clone(),
        nodes.clone(),
    )
    .unwrap()
    .with_project_id(id(crate::ProjectId::new, "proj-retail"));

    let target_same_project = WorkflowDefinition::new(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "loan"),
        id(WorkflowVersion::new, "2"),
        start,
        nodes,
    )
    .unwrap()
    .with_project_id(id(crate::ProjectId::new, "proj-sme"));

    let cfg = configuration(64);
    let empty = BTreeMap::new();
    let e1 = decide(
        &source,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 10,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &empty,
        },
    )
    .unwrap();
    let state = rehydrate(None, &e1);

    let plan = ProcessMigrationPlan {
        target_workflow_version: id(WorkflowVersion::new, "2"),
        activity_mappings: BTreeMap::new(),
        additional_variables: BTreeMap::new(),
        update_boundary_subscriptions: false,
    };

    let bad = validate_migration_plan(&source, &target_wrong_project, &state, &plan);
    assert!(!bad.valid);
    assert!(bad.issues.iter().any(|issue| issue.code == "PROJECT_MISMATCH"));

    let ok = validate_migration_plan(&source, &target_same_project, &state, &plan);
    assert!(ok.valid, "same project migration must succeed: {:?}", ok.issues);
}

#[test]
fn modify_workflow_instance_moves_active_token_and_replays_deterministically() {
    let start = id(NodeId::new, "start");
    let step_a = id(NodeId::new, "step-a");
    let step_b = id(NodeId::new, "step-b");
    let end = id(NodeId::new, "end");
    let def = WorkflowDefinition::new(
        id(TenantId::new, "tenant-a"),
        id(WorkflowType::new, "ops-mod"),
        id(WorkflowVersion::new, "1"),
        start.clone(),
        vec![
            (start, Node::Start { next: step_a.clone() }),
            (
                step_a.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "svc-a"),
                    next: step_b.clone(),
                },
            ),
            (
                step_b.clone(),
                Node::ServiceTask {
                    task_type: id(TaskType::new, "svc-b"),
                    next: end.clone(),
                },
            ),
            (end, Node::End),
        ],
    )
    .unwrap();

    let cfg = configuration(64);
    let empty = BTreeMap::new();
    let e1 = decide(
        &def,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 10,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &empty,
        },
    )
    .unwrap();
    let s1 = rehydrate(None, &e1);
    assert_eq!(s1.active_tokens.get(&step_a), Some(&1));

    let e2 = decide(
        &def,
        &s1,
        &Command::ModifyWorkflowInstance {
            cancel_node_ids: vec![step_a.clone()],
            activate_node_ids: vec![step_b.clone()],
            variables: BTreeMap::from([("moved_by".into(), WorkflowValue::String("ops".into()))]),
            reason: "manual reroute".into(),
            occurred_at_epoch_ms: 20,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &empty,
        },
    )
    .unwrap();
    let s2 = rehydrate(Some(s1), &e2);
    assert!(!s2.active_tokens.contains_key(&step_a));
    assert_eq!(s2.active_tokens.get(&step_b), Some(&1));
    assert_eq!(
        s2.variables.get("moved_by"),
        Some(&WorkflowValue::String("ops".into()))
    );
}
