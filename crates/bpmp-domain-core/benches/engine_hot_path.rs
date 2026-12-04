use std::collections::BTreeMap;

use bpmp_domain_core::{
    ActiveExecutionScope, BooleanExpression, BoundaryRuntimePolicy, Command, ComparisonOperator,
    ConfigId, ConfigVersion, ConfigurationScope, DEFAULT_HISTORY_LEVEL,
    DEFAULT_MAX_EXPRESSION_EVAL_STEPS, DEFAULT_MAX_LOOP_ITERATIONS,
    DEFAULT_MAX_SIGNAL_BROADCAST_TARGETS, DecisionContext, EnginePolicy, EngineWorkerPolicy,
    GuardExpression, GuardedTransition, InstanceState, KeyScope, LocalWasmPolicy,
    MultiInstanceDefinition, MultiInstanceMode, Node, NodeExecutionMetadata, NodeId, PolicyVersion,
    ProcessMigrationPlan, RemoteWorkerPolicy, ResolvedConfigSnapshot, RetryPolicy, ScopeInstanceId,
    ScopeKind, ScopedVariableView, TaskType, TenantId, VariableLookup, WorkflowDefinition,
    WorkflowExecutionContracts, WorkflowType, WorkflowValue, WorkflowVersion, decide,
    decide_migration, rehydrate, validate_migration_plan,
};
use criterion::{BenchmarkId, Criterion, black_box, criterion_group, criterion_main};

fn bench_config() -> ResolvedConfigSnapshot {
    ResolvedConfigSnapshot::new(
        ConfigId::new("bench-cfg").unwrap(),
        ConfigVersion::new("v1").unwrap(),
        PolicyVersion::new("p1").unwrap(),
        1,
        vec![ConfigurationScope::new(ScopeKind::Platform, "default").unwrap()],
        [3; 32],
        EnginePolicy {
            snapshot_interval_events: 100,
            max_events_per_decision: 256,
            max_multi_instance_cardinality: 100,
            default_multi_instance_parallelism: 16,
            boundary_runtime: BoundaryRuntimePolicy {
                projection_batch_size: 32,
                dispatch_batch_size: 32,
                max_dispatch_attempts: 3,
                retry_delay_ms: 1_000,
                lease_duration_ms: 30_000,
                max_timer_horizon_ms: 86_400_000,
                max_expression_bytes: 1_024,
                worker_id: "bench".into(),
                max_signal_id_bytes: 128,
                max_reference_bytes: 256,
                max_subscriptions_per_instance: 64,
                max_signal_broadcast_targets: DEFAULT_MAX_SIGNAL_BROADCAST_TARGETS,
            },
            command_timeout_ms: 10_000,
            optimistic_conflict_retry: RetryPolicy {
                max_attempts: 3,
                initial_backoff_ms: 10,
                max_backoff_ms: 100,
                multiplier_millis: 2_000,
            },
            local_wasm: LocalWasmPolicy {
                max_module_bytes: 64 * 1024,
                max_input_bytes: 32 * 1024,
                max_output_bytes: 32 * 1024,
                max_memory_bytes: 128 * 1024,
                max_wasm_stack_bytes: 512 * 1024,
                max_table_elements: 1024,
                max_instances: 1,
                max_tables: 1,
                max_memories: 1,
                fuel: 100_000,
            },
            event_payload_key_scope: KeyScope::new("tenant-bench/op").unwrap(),
            authorization_audit_key_scope: KeyScope::new("tenant-bench/audit").unwrap(),
            workers: EngineWorkerPolicy {
                poll_interval_ms: 100,
                outbox_batch_size: 64,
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
                    dispatch_batch_size: 16,
                    max_workers: 10,
                    max_credit_per_worker: 16,
                    max_capabilities_per_worker: 16,
                    lease_duration_ms: 30_000,
                    heartbeat_timeout_ms: 10_000,
                    max_identifier_bytes: 256,
                    max_protocol_version_bytes: 32,
                    stream_channel_capacity: 64,
                    max_input_bytes: 65_536,
                    max_output_bytes: 65_536,
                    max_attempts: 3,
                    retry_delay_ms: 1_000,
                },
            },
            max_loop_iterations: DEFAULT_MAX_LOOP_ITERATIONS,
            max_expression_eval_steps: DEFAULT_MAX_EXPRESSION_EVAL_STEPS,
            history_level: DEFAULT_HISTORY_LEVEL,
        },
    )
    .unwrap()
}

fn bench_scoped_variable_view_vs_flatten(c: &mut Criterion) {
    let mut group = c.benchmark_group("scoped_variable_lookup");
    for var_count in [50_usize, 200] {
        let mut root_vars = BTreeMap::new();
        for idx in 0..var_count {
            root_vars.insert(
                format!("var_{idx}"),
                WorkflowValue::String(format!("payload-value-{idx}-0123456789abcdef")),
            );
        }
        root_vars.insert("amount".into(), WorkflowValue::Integer(15_000));

        let scope1_id = ScopeInstanceId::new("scope-1").unwrap();
        let scope2_id = ScopeInstanceId::new("scope-2").unwrap();
        let mut scopes = BTreeMap::new();
        scopes.insert(
            scope1_id.clone(),
            ActiveExecutionScope {
                scope_node_id: NodeId::new("sub-1").unwrap(),
                start_node_id: NodeId::new("sub-1-start").unwrap(),
                parent_scope_instance_id: None,
                invocation: 1,
                local_variables: BTreeMap::from([(
                    "region".into(),
                    WorkflowValue::String("apac".into()),
                )]),
                iteration: None,
                retained_for_compensation: false,
                completed_activities: Vec::new(),
            },
        );
        scopes.insert(
            scope2_id.clone(),
            ActiveExecutionScope {
                scope_node_id: NodeId::new("sub-2").unwrap(),
                start_node_id: NodeId::new("sub-2-start").unwrap(),
                parent_scope_instance_id: Some(scope1_id),
                invocation: 1,
                local_variables: BTreeMap::from([("tier".into(), WorkflowValue::Integer(3))]),
                iteration: None,
                retained_for_compensation: false,
                completed_activities: Vec::new(),
            },
        );

        let guard = BooleanExpression::Comparison(GuardExpression {
            variable: "amount".into(),
            operator: ComparisonOperator::GreaterThan,
            literal: WorkflowValue::Integer(10_000),
        });

        group.bench_with_input(
            BenchmarkId::new("zero_alloc_scoped_view", var_count),
            &var_count,
            |b, _| {
                b.iter(|| {
                    let view = ScopedVariableView::new(&root_vars, &scopes, Some(&scope2_id));
                    black_box(guard.evaluate(&view).unwrap());
                    black_box(view.get_variable("tier"));
                    black_box(view.get_variable("region"));
                });
            },
        );

        group.bench_with_input(
            BenchmarkId::new("legacy_flatten_clone", var_count),
            &var_count,
            |b, _| {
                b.iter(|| {
                    let view = ScopedVariableView::new(&root_vars, &scopes, Some(&scope2_id));
                    let flat = view.flatten();
                    black_box(guard.evaluate(&flat).unwrap());
                    black_box(flat.get("tier"));
                    black_box(flat.get("region"));
                });
            },
        );
    }
    group.finish();
}

fn bench_engine_hot_path(c: &mut Criterion) {
    let start = NodeId::new("start").unwrap();
    let gw = NodeId::new("route").unwrap();
    let high = NodeId::new("approve_high").unwrap();
    let low = NodeId::new("approve_low").unwrap();
    let end = NodeId::new("end").unwrap();

    let def = WorkflowDefinition::new(
        TenantId::new("tenant-bench").unwrap(),
        WorkflowType::new("loan").unwrap(),
        WorkflowVersion::new("1").unwrap(),
        start.clone(),
        [
            (start, Node::Start { next: gw.clone() }),
            (
                gw,
                Node::ExclusiveGateway {
                    transitions: vec![
                        GuardedTransition {
                            target: high.clone(),
                            guard: Some(GuardExpression {
                                variable: "amount".into(),
                                operator: ComparisonOperator::GreaterThan,
                                literal: WorkflowValue::Integer(10_000),
                            }),
                            expression: None,
                            feel_expression: None,
                        },
                        GuardedTransition {
                            target: low.clone(),
                            guard: None,
                            expression: None,
                            feel_expression: None,
                        },
                    ],
                    coverage: None,
                },
            ),
            (
                high.clone(),
                Node::ServiceTask {
                    task_type: TaskType::new("high-approval").unwrap(),
                    next: end.clone(),
                },
            ),
            (
                low,
                Node::ServiceTask {
                    task_type: TaskType::new("low-approval").unwrap(),
                    next: end.clone(),
                },
            ),
            (end, Node::End),
        ],
    )
    .unwrap();

    let cfg = bench_config();
    let mut vars = BTreeMap::new();
    for idx in 0..100 {
        vars.insert(
            format!("attr_{idx}"),
            WorkflowValue::String(format!("value-{idx}")),
        );
    }
    vars.insert("amount".into(), WorkflowValue::Integer(25_000));
    let ctx = DecisionContext {
        configuration: &cfg,
        variables: &vars,
    };

    c.bench_function("decide_start_and_complete_with_100_vars", |b| {
        b.iter(|| {
            let start_events = decide(
                &def,
                &InstanceState::default(),
                &Command::StartWorkflow {
                    tenant_id: TenantId::new("tenant-bench").unwrap(),
                    occurred_at_epoch_ms: 1_000,
                },
                ctx,
            )
            .unwrap();
            let state = rehydrate(None, &start_events);
            let done_events = decide(
                &def,
                &state,
                &Command::CompleteServiceTask {
                    node_id: high.clone(),
                    outputs: BTreeMap::new(),
                    occurred_at_epoch_ms: 2_000,
                },
                ctx,
            )
            .unwrap();
            black_box(done_events);
        });
    });

    // Benchmark deterministic Process Instance Migration v1 -> v2.
    let v2_start = NodeId::new("start").unwrap();
    let v2_high = NodeId::new("approve_high_v2").unwrap();
    let v2_end = NodeId::new("end").unwrap();
    let def_v2 = WorkflowDefinition::new(
        TenantId::new("tenant-bench").unwrap(),
        WorkflowType::new("loan").unwrap(),
        WorkflowVersion::new("2").unwrap(),
        v2_start.clone(),
        [
            (
                v2_start,
                Node::Start {
                    next: v2_high.clone(),
                },
            ),
            (
                v2_high.clone(),
                Node::ServiceTask {
                    task_type: TaskType::new("high-approval").unwrap(),
                    next: v2_end.clone(),
                },
            ),
            (v2_end, Node::End),
        ],
    )
    .unwrap();
    let active_events = decide(
        &def,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: TenantId::new("tenant-bench").unwrap(),
            occurred_at_epoch_ms: 1_000,
        },
        ctx,
    )
    .unwrap();
    let active_state = rehydrate(None, &active_events);
    let plan = ProcessMigrationPlan {
        target_workflow_version: WorkflowVersion::new("2").unwrap(),
        activity_mappings: BTreeMap::from([(high.clone(), v2_high)]),
        additional_variables: BTreeMap::from([(
            "migrated".into(),
            WorkflowValue::Boolean(true),
        )]),
        update_boundary_subscriptions: true,
    };

    c.bench_function("process_migration_validate_and_decide", |b| {
        b.iter(|| {
            let report = validate_migration_plan(&def, &def_v2, &active_state, &plan);
            debug_assert!(report.valid);
            let ev = decide_migration(&def, &def_v2, &active_state, &plan, 2_000).unwrap();
            black_box(ev);
        });
    });

    // Benchmark concurrent multi-instance retained scopes (8 parallel iterations).
    let mi_start = NodeId::new("start").unwrap();
    let mi_task = NodeId::new("review").unwrap();
    let mi_end = NodeId::new("end").unwrap();
    let mi_def = WorkflowDefinition::new_with_execution_contracts(
        TenantId::new("tenant-bench").unwrap(),
        WorkflowType::new("mi-bench").unwrap(),
        WorkflowVersion::new("1").unwrap(),
        mi_start.clone(),
        [
            (
                mi_start,
                Node::Start {
                    next: mi_task.clone(),
                },
            ),
            (
                mi_task.clone(),
                Node::ServiceTask {
                    task_type: TaskType::new("item-work").unwrap(),
                    next: mi_end.clone(),
                },
            ),
            (mi_end, Node::End),
        ],
        std::iter::empty(),
        WorkflowExecutionContracts {
            node_metadata: vec![(
                mi_task.clone(),
                NodeExecutionMetadata {
                    multi_instance: Some(MultiInstanceDefinition {
                        mode: MultiInstanceMode::Parallel,
                        collection_expression: Some("items".into()),
                        item_variable: Some("item".into()),
                        cardinality_expression: None,
                        max_parallelism: Some(8),
                        completion_condition: None,
                        completion_feel_expression: None,
                        aggregations: Vec::new(),
                    }),
                    ..NodeExecutionMetadata::default()
                },
            )],
            ..WorkflowExecutionContracts::default()
        },
    )
    .unwrap();
    let mi_vars = BTreeMap::from([(
        "items".into(),
        WorkflowValue::List((0..8).map(WorkflowValue::Integer).collect()),
    )]);
    let mi_ctx = DecisionContext {
        configuration: &cfg,
        variables: &mi_vars,
    };
    c.bench_function("multi_instance_8_parallel_retained_scopes", |b| {
        b.iter(|| {
            let ev = decide(
                &mi_def,
                &InstanceState::default(),
                &Command::StartWorkflow {
                    tenant_id: TenantId::new("tenant-bench").unwrap(),
                    occurred_at_epoch_ms: 1_000,
                },
                mi_ctx,
            )
            .unwrap();
            black_box(ev);
        });
    });
}

criterion_group!(
    benches,
    bench_scoped_variable_view_vs_flatten,
    bench_engine_hot_path
);
criterion_main!(benches);
