use std::collections::BTreeMap;

use bpmp_adapter_rocksdb::{RocksDbConfig, RocksDbWorkflowStore};
use bpmp_domain_core::{
    ActorId, BoundaryTimerKind, BoundaryTrigger, CommandId, ConfigVersion, CorrelationId,
    DomainEvent, IdempotencyKey, InstanceId, KeyScope, NodeId, PolicyVersion, TenantId,
    WorkflowType, WorkflowVersion, rehydrate,
};
use bpmp_engine::{
    AuthorizationAudit, BoundaryProjectionMutation, BoundaryRuntimeStorePort,
    BoundarySubscriptionKey, CommitRequest, CommittedResult, EVENT_SCHEMA_VERSION, EventEnvelope,
    EventMetadata, LifecycleMaintenancePolicy, LifecycleMaintenancePort, OutboxStorePort,
    ProjectedBoundarySubscription, SnapshotEnvelope, TimerSchedule, WorkflowStorePort,
};
use bpmp_payload_crypto::{CryptoError, EncryptedPayload, EncryptionContext, PayloadCryptoPort};
use criterion::{Criterion, black_box, criterion_group, criterion_main};

#[derive(Clone, Copy)]
struct BenchCrypto;

impl PayloadCryptoPort for BenchCrypto {
    fn encrypt(
        &self,
        context: EncryptionContext<'_>,
        plaintext: &[u8],
    ) -> Result<EncryptedPayload, CryptoError> {
        Ok(EncryptedPayload {
            key_scope: context.key_scope.clone(),
            key_version: "v1".into(),
            key_epoch: 1,
            algorithm: "BENCH-NOP".into(),
            nonce: vec![0; 12],
            ciphertext: plaintext.to_vec(),
        })
    }

    fn decrypt(
        &self,
        _associated_data: &[u8],
        payload: &EncryptedPayload,
    ) -> Result<Vec<u8>, CryptoError> {
        Ok(payload.ciphertext.clone())
    }
}

fn read_vm_rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|contents| {
            contents.lines().find_map(|line| {
                line.strip_prefix("VmRSS:")
                    .and_then(|rest| rest.split_whitespace().next())
                    .and_then(|val| val.parse::<u64>().ok())
            })
        })
        .unwrap_or(0)
}

fn bench_rocksdb_secondary_indices_and_lifecycle(c: &mut Criterion) {
    let dir = tempfile::tempdir().unwrap();
    let store = RocksDbWorkflowStore::open(
        RocksDbConfig {
            path: dir.path().to_path_buf(),
            max_open_files: 256,
            write_buffer_size_bytes: 4 * 1024 * 1024,
            max_background_jobs: 2,
            max_replay_events: 1_000,
        },
        BenchCrypto,
    )
    .unwrap();

    // Populate 1,000 armed subscriptions across 10 signal refs + 200 active timers.
    let tenant = TenantId::new("tenant-bench").unwrap();
    let mut mutations = Vec::with_capacity(1_200);
    for idx in 0..1_000_u32 {
        let signal_bucket = idx % 100; // 10 instances match "sig-0" out of 1,000 total!
        mutations.push(BoundaryProjectionMutation::Upsert(
            ProjectedBoundarySubscription {
                key: BoundarySubscriptionKey {
                    tenant_id: tenant.clone(),
                    instance_id: InstanceId::new(format!("inst-{idx}")).unwrap(),
                    boundary_event_id: NodeId::new(format!("sig-ev-{idx}")).unwrap(),
                },
                attached_node_id: NodeId::new("wait").unwrap(),
                target_node_id: NodeId::new("resume").unwrap(),
                cancel_activity: true,
                trigger: BoundaryTrigger::Signal {
                    signal_ref: format!("sig-{signal_bucket}"),
                },
                armed_at_epoch_ms: 1_000,
                armed_event_id: format!("ev-{idx}"),
                timer_schedule: None,
                workflow_type: WorkflowType::new("order").unwrap(),
                workflow_version: WorkflowVersion::new("1").unwrap(),
            },
        ));
    }
    for idx in 0..200_u32 {
        mutations.push(BoundaryProjectionMutation::Upsert(
            ProjectedBoundarySubscription {
                key: BoundarySubscriptionKey {
                    tenant_id: tenant.clone(),
                    instance_id: InstanceId::new(format!("timer-inst-{idx}")).unwrap(),
                    boundary_event_id: NodeId::new(format!("timer-ev-{idx}")).unwrap(),
                },
                attached_node_id: NodeId::new("wait").unwrap(),
                target_node_id: NodeId::new("escalate").unwrap(),
                cancel_activity: true,
                trigger: BoundaryTrigger::Timer {
                    kind: BoundaryTimerKind::Duration,
                    expression: "PT1H".into(),
                },
                armed_at_epoch_ms: 1_000,
                armed_event_id: format!("tev-{idx}"),
                timer_schedule: Some(TimerSchedule {
                    due_at_epoch_ms: 10_000 + u64::from(idx),
                    interval_ms: None,
                    remaining_firings: Some(1),
                }),
                workflow_type: WorkflowType::new("order").unwrap(),
                workflow_version: WorkflowVersion::new("1").unwrap(),
            },
        ));
    }
    store.apply_projection(0, 1_200, &mutations).unwrap();

    let mut broadcast_seq = 0_u64;
    c.bench_function("rocksdb_signal_broadcast_secondary_index_1000_subs", |b| {
        b.iter(|| {
            broadcast_seq += 1;
            let res = store
                .broadcast_signal(
                    &tenant,
                    &format!("bcast-{broadcast_seq}"),
                    "sig-0",
                    None,
                    2_000,
                    "bench-auth",
                    100,
                )
                .unwrap();
            black_box(res);
        });
    });

    c.bench_function("rocksdb_list_active_timers_tenant_index_1200_subs", |b| {
        b.iter(|| {
            let timers = store.list_active_timers(&tenant, None, 50).unwrap();
            black_box(timers);
        });
    });

    // Populate 200 completed instances + run lifecycle maintenance pass & report RSS.
    let rss_before = read_vm_rss_kb();
    for idx in 0..200_u32 {
        let inst_id = InstanceId::new(format!("done-{idx}")).unwrap();
        let cmd_id = CommandId::new(format!("cmd-done-{idx}")).unwrap();
        let ev = EventEnvelope {
            metadata: EventMetadata {
                event_id: format!("ev-done-{idx}"),
                tenant_id: tenant.clone(),
                instance_id: inst_id.clone(),
                sequence: 1,
                schema_version: EVENT_SCHEMA_VERSION,
                correlation_id: CorrelationId::new("corr-bench").unwrap(),
                causation_command_id: cmd_id.clone(),
                occurred_at_epoch_ms: 1_000,
                config_version: ConfigVersion::new("cfg-1").unwrap(),
                policy_version: PolicyVersion::new("pol-1").unwrap(),
                actor_id: ActorId::new("actor-bench").unwrap(),
                encryption_key_scope: KeyScope::new("tenant-bench/op").unwrap(),
                workflow_type: WorkflowType::new("order").unwrap(),
                workflow_version: WorkflowVersion::new("1").unwrap(),
                project_id: None,
            },
            event: DomainEvent::WorkflowCompleted {
                occurred_at_epoch_ms: 1_000,
            },
        };
        let state = rehydrate(None, &[ev.event.clone()]);
        store
            .commit(CommitRequest {
                tenant_id: tenant.clone(),
                instance_id: inst_id.clone(),
                actor_id: ActorId::new("actor-bench").unwrap(),
                idempotency_key: IdempotencyKey::new(format!("idem-done-{idx}")).unwrap(),
                command_id: cmd_id.clone(),
                expected_version: 0,
                events: vec![ev],
                snapshot: Some(SnapshotEnvelope {
                    tenant_id: tenant.clone(),
                    instance_id: inst_id.clone(),
                    workflow_type: WorkflowType::new("order").unwrap(),
                    workflow_version: WorkflowVersion::new("1").unwrap(),
                    state,
                    config_version: ConfigVersion::new("cfg-1").unwrap(),
                    policy_version: PolicyVersion::new("pol-1").unwrap(),
                    encryption_key_scope: KeyScope::new("tenant-bench/op").unwrap(),
                }),
                authorization_audit: AuthorizationAudit {
                    decision_id: format!("allow-{idx}"),
                    tenant_id: tenant.clone(),
                    actor_id: ActorId::new("actor-bench").unwrap(),
                    workload_id: "bench".into(),
                    roles: vec!["admin".into()],
                    action: "COMPLETE".into(),
                    workflow_type: WorkflowType::new("order").unwrap(),
                    workflow_version: WorkflowVersion::new("1").unwrap(),
                    instance_id: inst_id,
                    active_node_id: "end".into(),
                    policy_version: PolicyVersion::new("pol-1").unwrap(),
                    config_version: ConfigVersion::new("cfg-1").unwrap(),
                    bundle_sequence: 1,
                    revoke_epoch: 1,
                    occurred_at_epoch_ms: 1_000,
                    command_id: cmd_id,
                    correlation_id: CorrelationId::new("corr-bench").unwrap(),
                    matched_grant_ids: vec!["g1".into()],
                    resource_branch_id: None,
                    resource_branch_ancestry: Vec::new(),
                    organization_version: 0,
                    encryption_key_scope: KeyScope::new("tenant-bench/audit").unwrap(),
                },
                result: CommittedResult {
                    version: 1,
                    event_ids: vec![format!("ev-done-{idx}")],
                    config_version: ConfigVersion::new("cfg-1").unwrap(),
                    policy_version: PolicyVersion::new("pol-1").unwrap(),
                },
            })
            .unwrap();
    }
    store.checkpoint(0, 200).unwrap();
    let report = store
        .run_lifecycle_maintenance(&LifecycleMaintenancePolicy {
            now_epoch_ms: 100_000,
            prune_pre_snapshot_events: true,
            keep_tail_events_before_snapshot: 0,
            completed_instance_ttl_ms: 10_000,
            outbox_retain_tail_records: 10,
            idempotency_ttl_ms: 10_000,
            dedup_ttl_ms: 10_000,
            boundary_signal_ttl_ms: 10_000,
            max_records_per_run: 5_000,
            compact_after_prune: true,
        })
        .unwrap();
    let rss_after = read_vm_rss_kb();
    eprintln!(
        "[MEM/LIFECYCLE] archived={}, pruned_outbox={}, pruned_idem={}, pruned_dedup={}, compacted_cfs={:?}, VmRSS_before={}KB, VmRSS_after={}KB",
        report.archived_completed_instances,
        report.pruned_outbox_records,
        report.pruned_idempotency_records,
        report.pruned_dedup_records,
        report.compacted_column_families,
        rss_before,
        rss_after,
    );
    let _ = BTreeMap::<String, String>::new();
}

criterion_group!(benches, bench_rocksdb_secondary_indices_and_lifecycle);
criterion_main!(benches);
