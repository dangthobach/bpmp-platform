use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::Path;

use bpmp_authz_contracts::authorization::v1::AuthorizationAuditRecord as ContractAuthorizationAuditRecord;
use bpmp_contracts::storage::v1::{
    EncryptedAuthorizationAuditRecord, EncryptedEventRecord, EncryptedSnapshotRecord,
};
use bpmp_domain_core::{
    ActorId, BoundaryTimerKind, BoundaryTrigger, CommandId, ConfigVersion, CorrelationId,
    DomainEvent, IdempotencyKey, InstanceId, KeyScope, Lifecycle, NodeId, PolicyVersion, TenantId,
    WorkflowType, WorkflowVersion, rehydrate,
};
use bpmp_engine::{
    AuthorizationAudit, BoundaryProjectionMutation, BoundaryRuntimeStorePort, BoundarySignal,
    BoundarySignalKind, BoundarySubscriptionKey, CommitOutcome, CommitRequest, CommittedResult,
    EVENT_SCHEMA_VERSION, EventCodec, EventEnvelope, EventMetadata, GovernanceTransitionPlan,
    HistoryReadPort, LifecycleMaintenancePolicy, LifecycleMaintenancePort, OutboxError,
    OutboxStorePort, ProjectedBoundarySubscription, RemoteTask, RemoteTaskClaimRequest,
    SignalEnqueueOutcome, SnapshotEnvelope, StoreError, TimerDispatchCompletion, TimerSchedule,
    WorkflowStorePort,
};
use bpmp_governance_domain::{
    AbortAndReconcileDecision, CompensationLedgerEntry, CompensationStatus, GovernanceAuditRef,
    ReconciliationWorkItem,
};
use bpmp_payload_crypto::{CryptoError, EncryptedPayload, EncryptionContext, PayloadCryptoPort};
use bpmp_raft_state_machine::{
    ApplyOutcome, AtomicStateStorage, ExpectedValue, Mutation, Precondition, StateMachineLimits,
    StateMachineMetadata, StorageKey,
};
use prost::Message;

use super::governance_store::compensation_ledger_storage_key;
use super::keys::{
    authorization_audit_storage_key, event_storage_key, snapshot_storage_key,
};
use super::raft_state::BoundedSnapshotWriter;
use super::*;

#[derive(Clone, Copy)]
struct TestCrypto {
    fail: bool,
}

impl PayloadCryptoPort for TestCrypto {
    fn encrypt(
        &self,
        context: EncryptionContext<'_>,
        plaintext: &[u8],
    ) -> Result<EncryptedPayload, CryptoError> {
        if self.fail {
            return Err(CryptoError::KeyUnavailable);
        }
        Ok(EncryptedPayload {
            key_scope: context.key_scope.clone(),
            key_version: "test-key-v1".into(),
            key_epoch: 1,
            algorithm: "test-only-xor".into(),
            nonce: vec![1, 2, 3],
            ciphertext: plaintext.iter().map(|byte| byte ^ 0xA5).collect(),
        })
    }

    fn decrypt(
        &self,
        _associated_data: &[u8],
        payload: &EncryptedPayload,
    ) -> Result<Vec<u8>, CryptoError> {
        if self.fail {
            return Err(CryptoError::KeyUnavailable);
        }
        Ok(payload.ciphertext.iter().map(|byte| byte ^ 0xA5).collect())
    }
}

#[derive(Clone, Copy)]
struct RevokedCrypto;

impl PayloadCryptoPort for RevokedCrypto {
    fn encrypt(
        &self,
        _context: EncryptionContext<'_>,
        _plaintext: &[u8],
    ) -> Result<EncryptedPayload, CryptoError> {
        Err(CryptoError::KeyRevoked)
    }

    fn decrypt(
        &self,
        _associated_data: &[u8],
        _payload: &EncryptedPayload,
    ) -> Result<Vec<u8>, CryptoError> {
        Err(CryptoError::KeyRevoked)
    }
}

fn config(path: &Path) -> RocksDbConfig {
    RocksDbConfig {
        path: path.to_owned(),
        max_open_files: 64,
        write_buffer_size_bytes: 1_048_576,
        max_background_jobs: 2,
        max_replay_events: 100,
    }
}

#[test]
fn configured_write_buffer_is_persisted_for_every_named_column_family() {
    let directory = tempfile::tempdir().unwrap();
    let settings = config(directory.path());
    let _store =
        RocksDbWorkflowStore::open(settings.clone(), TestCrypto { fail: false }).unwrap();
    let latest = std::fs::read_dir(directory.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("OPTIONS-")
        })
        .max()
        .unwrap();
    let options = std::fs::read_to_string(latest).unwrap();
    let expected = format!("write_buffer_size={}", settings.write_buffer_size_bytes);
    for name in authoritative_column_families().iter().copied().chain([
        RAFT_LOG_CF,
        RAFT_META_CF,
        RAFT_STATE_META_CF,
    ]) {
        let section = format!("[CFOptions \"{name}\"]");
        let (_, tail) = options.split_once(&section).unwrap();
        let body = tail.split("\n[").next().unwrap();
        assert!(
            body.lines().any(|line| line.trim() == expected),
            "buffer setting missing for {name}"
        );
    }
}

#[test]
fn native_checkpoint_restores_encrypted_state_and_original_idempotency() {
    let directory = tempfile::tempdir().unwrap();
    let backup = directory.path().join("checkpoint");
    let store = RocksDbWorkflowStore::open(
        config(&directory.path().join("live")),
        TestCrypto { fail: false },
    )
    .unwrap();
    store.commit(request()).unwrap();
    let health = store.diagnostics().unwrap();
    assert_eq!(health[EVENTS_CF].background_errors, Some(0));
    store.create_checkpoint(&backup).unwrap();
    assert!(store.create_checkpoint(&backup).is_err());
    assert!(
        store
            .create_checkpoint(&directory.path().join("live/nested"))
            .is_err()
    );
    let restored =
        RocksDbWorkflowStore::open(config(&backup), TestCrypto { fail: false }).unwrap();
    assert!(matches!(
        restored.commit(request()).unwrap(),
        CommitOutcome::Duplicate(_)
    ));
    assert_eq!(
        restored.publisher_checkpoint().unwrap(),
        store.publisher_checkpoint().unwrap()
    );
}

#[test]
fn corrupted_manifest_fails_closed_instead_of_creating_empty_store() {
    let directory = tempfile::tempdir().unwrap();
    let store =
        RocksDbWorkflowStore::open(config(directory.path()), TestCrypto { fail: false })
            .unwrap();
    store.commit(request()).unwrap();
    drop(store);
    std::fs::write(
        directory.path().join("CURRENT"),
        b"MANIFEST-does-not-exist\n",
    )
    .unwrap();
    assert!(
        RocksDbWorkflowStore::open(config(directory.path()), TestCrypto { fail: false })
            .is_err()
    );
}

#[test]
#[ignore = "requires a dedicated small BPMP_ROCKSDB_FAULT_DIR filesystem"]
fn disk_full_write_batch_preserves_state_and_applied_metadata() {
    let root = std::env::var_os("BPMP_ROCKSDB_FAULT_DIR")
        .expect("dedicated fault filesystem required");
    let directory = tempfile::tempdir_in(root).unwrap();
    let store =
        RocksDbWorkflowStore::open(config(directory.path()), TestCrypto { fail: false })
            .unwrap();
    let state = store
        .authoritative_state_storage(128 * 1024 * 1024)
        .unwrap();
    let reservation = directory.path().join("fault-space-reservation");
    std::fs::write(&reservation, vec![0; 8 * 1024 * 1024]).unwrap();
    let key = StorageKey {
        column_family: EVENTS_CF.into(),
        key: b"disk-full".to_vec(),
    };
    let batch = PreparedAtomicBatch::new(
        "disk-full".into(),
        b"disk-full".to_vec(),
        vec![Precondition {
            storage_key: key.clone(),
            expected: ExpectedValue::Missing,
        }],
        vec![Mutation::Put {
            storage_key: key.clone(),
            value: vec![0; 20 * 1024 * 1024],
        }],
        Vec::new(),
    );
    let mut limits = raft_limits();
    limits.max_batch_bytes = 128 * 1024 * 1024;
    let metadata = StateMachineMetadata {
        last_applied: Some(openraft::LogId::new(
            openraft::CommittedLeaderId::new(1, 1),
            1,
        )),
        ..Default::default()
    };
    assert!(state.apply(&batch, &limits, &metadata).is_err());
    assert_eq!(state.load_metadata().unwrap().last_applied, None);
    assert!(
        store
            .db
            .get_cf(cf(&store.db, EVENTS_CF).unwrap(), &key.key)
            .unwrap()
            .is_none()
    );
    drop(state);
    drop(store);
    std::fs::remove_file(reservation).unwrap();
    let reopened =
        RocksDbWorkflowStore::open(config(directory.path()), TestCrypto { fail: false })
            .unwrap();
    assert!(
        reopened
            .db
            .get_cf(cf(&reopened.db, EVENTS_CF).unwrap(), &key.key)
            .unwrap()
            .is_none()
    );
}

#[test]
fn snapshot_export_and_raft_log_do_not_wait_for_state_write_lock() {
    let directory = tempfile::tempdir().unwrap();
    let store =
        RocksDbWorkflowStore::open(config(directory.path()), TestCrypto { fail: false })
            .unwrap();
    let state = store.authoritative_state_storage(1024 * 1024).unwrap();
    let guard = store.commit_lock.lock().unwrap();
    assert!(store.raft_log_lock.try_lock().is_ok());
    let (tx, rx) = std::sync::mpsc::channel();
    let worker =
        std::thread::spawn(move || tx.send(state.export_snapshot_with_metadata()).unwrap());
    let result = rx.recv_timeout(std::time::Duration::from_secs(2));
    drop(guard);
    worker.join().unwrap();
    assert!(result.unwrap().is_ok());
}

#[test]
fn snapshot_bound_is_enforced_on_serialized_bytes_before_buffer_growth() {
    let directory = tempfile::tempdir().unwrap();
    let store =
        RocksDbWorkflowStore::open(config(directory.path()), TestCrypto { fail: false })
            .unwrap();
    let state = store.authoritative_state_storage(64).unwrap();
    assert!(
        state
            .export_snapshot()
            .unwrap_err()
            .0
            .contains("configured byte limit")
    );
    let mut writer = BoundedSnapshotWriter {
        bytes: Vec::new(),
        limit: 3,
    };
    writer.write_all(b"abc").unwrap();
    assert!(writer.write_all(b"d").is_err());
    assert_eq!(writer.bytes, b"abc");
}

fn raft_limits() -> StateMachineLimits {
    StateMachineLimits {
        max_conditions: 64,
        max_snapshot_bytes: 64 * 1024 * 1024,
        snapshot_directory: std::env::temp_dir(),
        max_mutations: 64,
        max_batch_bytes: 1024 * 1024,
        append_only_column_families: BTreeSet::from([
            EVENTS_CF.into(),
            DEDUP_CF.into(),
            OUTBOX_CF.into(),
            IDEMPOTENCY_CF.into(),
            AUTHORIZATION_AUDIT_CF.into(),
            COMPENSATION_LEDGER_CF.into(),
            RECONCILIATION_WORK_ITEMS_CF.into(),
            GOVERNANCE_AUDIT_CF.into(),
        ]),
    }
}

fn raft_metadata() -> StateMachineMetadata {
    StateMachineMetadata::default()
}

fn event() -> EventEnvelope {
    EventEnvelope {
        metadata: EventMetadata {
            event_id: "event-1".into(),
            tenant_id: TenantId::new("tenant-a").unwrap(),
            instance_id: InstanceId::new("instance-1").unwrap(),
            sequence: 1,
            schema_version: EVENT_SCHEMA_VERSION,
            correlation_id: CorrelationId::new("correlation-1").unwrap(),
            causation_command_id: CommandId::new("command-1").unwrap(),
            occurred_at_epoch_ms: 42,
            config_version: ConfigVersion::new("config-1").unwrap(),
            policy_version: PolicyVersion::new("policy-1").unwrap(),
            actor_id: ActorId::new("actor-1").unwrap(),
            encryption_key_scope: KeyScope::new("tenant-a/operational").unwrap(),
            workflow_type: WorkflowType::new("order").unwrap(),
            workflow_version: WorkflowVersion::new("1").unwrap(),
        }    project_id: None,
        },
        event: DomainEvent::WorkflowStarted {
            tenant_id: TenantId::new("tenant-a").unwrap(),
            workflow_type: WorkflowType::new("order").unwrap(),
            workflow_version: WorkflowVersion::new("1").unwrap(),
            start_node_id: NodeId::new("start").unwrap(),
            initial_variables: BTreeMap::default(),
            resource_branch_id: None,
            resource_branch_ancestry: Vec::new(),
            organization_version: 0,
            parent_instance_id: None,
            parent_node_id: None,
            root_instance_id: None,
            occurred_at_epoch_ms: 42,
        },
    }
}

fn pending_ledger_entry() -> CompensationLedgerEntry {
    CompensationLedgerEntry {
        tenant_id: "tenant-a".into(),
        instance_id: "instance-1".into(),
        saga_ref: "saga-1".into(),
        ledger_entry_id: "ledger-1".into(),
        effect_sequence: 1,
        ledger_sequence: 1,
        side_effect_type: "payment".into(),
        target_system: "bank".into(),
        handler_ref: "refund-v1".into(),
        opaque_operation_ref: "opaque-operation".into(),
        idempotency_key: "effect-idempotency".into(),
        status: CompensationStatus::Pending,
        updated_at_epoch_ms: 40,
    }
}

fn governance_plan() -> GovernanceTransitionPlan {
    let mut update = pending_ledger_entry();
    update.ledger_sequence = 2;
    update.status = CompensationStatus::ReconciliationRequired;
    update.updated_at_epoch_ms = 50;
    let state = bpmp_domain_core::InstanceState {
        lifecycle: Lifecycle::TerminatedForCompliance,
        sequence: 1,
        ..bpmp_domain_core::InstanceState::default()
    };
    let event = EventEnvelope {
        metadata: EventMetadata {
            event_id: "governance-command:1".into(),
            tenant_id: TenantId::new("tenant-a").unwrap(),
            instance_id: InstanceId::new("instance-1").unwrap(),
            sequence: 1,
            schema_version: EVENT_SCHEMA_VERSION,
            correlation_id: CorrelationId::new("governance-correlation").unwrap(),
            causation_command_id: CommandId::new("governance-command").unwrap(),
            occurred_at_epoch_ms: 50,
            config_version: ConfigVersion::new("config-1").unwrap(),
            policy_version: PolicyVersion::new("policy-1").unwrap(),
            actor_id: ActorId::new("requester").unwrap(),
            encryption_key_scope: KeyScope::new("tenant-a/governance").unwrap(),
            workflow_type: WorkflowType::new("order").unwrap(),
            workflow_version: WorkflowVersion::new("1").unwrap(),
        }    project_id: None,
        },
        event: DomainEvent::WorkflowTerminatedForCompliance {
            policy_id: "erasure-policy".into(),
            request_digest: [8; 32],
            reason_code: "legal-deadline".into(),
            reconciliation_count: 1,
            occurred_at_epoch_ms: 50,
        },
    };
    GovernanceTransitionPlan {
        snapshot: SnapshotEnvelope {
            tenant_id: TenantId::new("tenant-a").unwrap(),
            instance_id: InstanceId::new("instance-1").unwrap(),
            workflow_type: WorkflowType::new("order").unwrap(),
            workflow_version: WorkflowVersion::new("1").unwrap(),
            state,
            config_version: ConfigVersion::new("config-1").unwrap(),
            policy_version: PolicyVersion::new("policy-1").unwrap(),
            encryption_key_scope: KeyScope::new("tenant-a/governance").unwrap(),
        },
        event,
        ledger_updates: vec![update],
        decision: AbortAndReconcileDecision {
            request_digest: [8; 32],
            ledger_digest: [9; 32],
            requester_audit: GovernanceAuditRef {
                actor_id: "requester".into(),
                approved_at_epoch_ms: 45,
                key_id: "requester-key".into(),
            },
            approver_audits: vec![GovernanceAuditRef {
                actor_id: "approver".into(),
                approved_at_epoch_ms: 46,
                key_id: "approver-key".into(),
            }],
            work_items: vec![ReconciliationWorkItem {
                tenant_id: "tenant-a".into(),
                instance_id: "instance-1".into(),
                reconciliation_id: "reconciliation-1".into(),
                ledger_entry_id: "ledger-1".into(),
                side_effect_type: "payment".into(),
                target_system: "bank".into(),
                handler_ref: "refund-v1".into(),
                opaque_operation_ref: "opaque-operation".into(),
                deadline_epoch_ms: 500,
            }],
        },
    }
}

fn boundary_subscription(
    boundary_event_id: &str,
    trigger: BoundaryTrigger,
    timer_schedule: Option<TimerSchedule>,
) -> ProjectedBoundarySubscription {
    ProjectedBoundarySubscription {
        key: BoundarySubscriptionKey {
            tenant_id: TenantId::new("tenant-a").unwrap(),
            instance_id: InstanceId::new("instance-1").unwrap(),
            boundary_event_id: NodeId::new(boundary_event_id).unwrap(),
        },
        attached_node_id: NodeId::new("work").unwrap(),
        target_node_id: NodeId::new("recovery").unwrap(),
        cancel_activity: false,
        trigger,
        armed_at_epoch_ms: 100,
        armed_event_id: format!("armed-{boundary_event_id}"),
        timer_schedule,
        workflow_type: WorkflowType::new("boundary-workflow").unwrap(),
        workflow_version: WorkflowVersion::new("1").unwrap(),
    }
}

fn request() -> CommitRequest {
    CommitRequest {
        tenant_id: TenantId::new("tenant-a").unwrap(),
        instance_id: InstanceId::new("instance-1").unwrap(),
        actor_id: ActorId::new("actor-1").unwrap(),
        idempotency_key: IdempotencyKey::new("idempotency-1").unwrap(),
        command_id: CommandId::new("command-1").unwrap(),
        expected_version: 0,
        events: vec![event()],
        snapshot: Some(SnapshotEnvelope {
            tenant_id: TenantId::new("tenant-a").unwrap(),
            instance_id: InstanceId::new("instance-1").unwrap(),
            workflow_type: WorkflowType::new("order").unwrap(),
            workflow_version: WorkflowVersion::new("1").unwrap(),
            state: bpmp_domain_core::InstanceState {
                lifecycle: Lifecycle::Active {
                    active_node: NodeId::new("start").unwrap(),
                },
                sequence: 1,
                resource_branch_id: None,
                resource_branch_ancestry: Vec::new(),
                organization_version: 0,
                variables: BTreeMap::default(),
                active_tokens: BTreeMap::default(),
                pending_gateway_joins: BTreeMap::default(),
                active_multi_instances: BTreeMap::default(),
                active_boundary_subscriptions: BTreeMap::default(),
                active_scopes: BTreeMap::default(),
                scope_invocation_counts: BTreeMap::default(),
                active_cases: BTreeMap::default(),
                ..bpmp_domain_core::InstanceState::default()
            },
            config_version: ConfigVersion::new("config-1").unwrap(),
            policy_version: PolicyVersion::new("policy-1").unwrap(),
            encryption_key_scope: KeyScope::new("tenant-a/operational").unwrap(),
        }),
        authorization_audit: AuthorizationAudit {
            decision_id: "allow:command-1".into(),
            tenant_id: TenantId::new("tenant-a").unwrap(),
            actor_id: ActorId::new("actor-1").unwrap(),
            workload_id: "api-gateway".into(),
            roles: vec!["operator".into()],
            action: "START".into(),
            workflow_type: WorkflowType::new("order").unwrap(),
            workflow_version: WorkflowVersion::new("1").unwrap(),
            instance_id: InstanceId::new("instance-1").unwrap(),
            active_node_id: "start".into(),
            policy_version: PolicyVersion::new("policy-1").unwrap(),
            config_version: ConfigVersion::new("config-1").unwrap(),
            bundle_sequence: 1,
            revoke_epoch: 1,
            occurred_at_epoch_ms: 42,
            command_id: CommandId::new("command-1").unwrap(),
            correlation_id: CorrelationId::new("correlation-1").unwrap(),
            matched_grant_ids: vec!["allow-start".into()],
            resource_branch_id: None,
            resource_branch_ancestry: Vec::new(),
            organization_version: 0,
            encryption_key_scope: KeyScope::new("tenant-a/compliance-audit").unwrap(),
        },
        result: CommittedResult {
            version: 1,
            event_ids: vec!["event-1".into()],
            config_version: ConfigVersion::new("config-1").unwrap(),
            policy_version: PolicyVersion::new("policy-1").unwrap(),
        },
    }
}

#[test]
fn workflow_raft_batch_atomically_commits_encrypted_state_idempotency_audit_and_outbox() {
    let directory = tempfile::tempdir().unwrap();
    let store =
        RocksDbWorkflowStore::open(config(directory.path()), TestCrypto { fail: false })
            .unwrap();
    let request = request();
    let WorkflowCommitPreparation::Proposal(batch) =
        store.prepare_workflow_batch(&request).unwrap()
    else {
        panic!("new command must produce a Raft proposal");
    };
    batch.validate(&raft_limits()).unwrap();
    let state = store.authoritative_state_storage(1024 * 1024).unwrap();

    let response = state
        .apply(&batch, &raft_limits(), &raft_metadata())
        .unwrap();
    let outcome = store.resolve_workflow_apply(&request, &response).unwrap();

    assert_eq!(outcome, CommitOutcome::Committed(request.result.clone()));
    assert_eq!(
        store
            .load(&request.tenant_id, &request.instance_id)
            .unwrap()
            .version,
        1
    );
    assert_eq!(store.read_after(0, 10).unwrap().len(), 1);
    assert!(
        store
            .db
            .get_cf(
                cf(&store.db, AUTHORIZATION_AUDIT_CF).unwrap(),
                authorization_audit_storage_key(&request.tenant_id, &request.command_id),
            )
            .unwrap()
            .is_some()
    );
    assert!(matches!(
        store.prepare_workflow_batch(&request).unwrap(),
        WorkflowCommitPreparation::AlreadyCommitted(result) if result == request.result
    ));
}

#[test]
#[allow(clippy::too_many_lines)]
fn commit_is_encrypted_atomic_and_replays_after_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let expected_event = event();
    {
        let store =
            RocksDbWorkflowStore::open(config(directory.path()), TestCrypto { fail: false })
                .unwrap();
        assert!(matches!(
            store.commit(request()).unwrap(),
            CommitOutcome::Committed(_)
        ));

        let key = event_storage_key(
            &TenantId::new("tenant-a").unwrap(),
            &InstanceId::new("instance-1").unwrap(),
            1,
        );
        let stored = store
            .db
            .get_cf(cf(&store.db, EVENTS_CF).unwrap(), key)
            .unwrap()
            .unwrap();
        let record = EncryptedEventRecord::decode(stored.as_slice()).unwrap();
        assert_ne!(record.ciphertext, EventCodec::encode(&expected_event));
        let snapshot_key = snapshot_storage_key(
            &TenantId::new("tenant-a").unwrap(),
            &InstanceId::new("instance-1").unwrap(),
        );
        let snapshot_bytes = store
            .db
            .get_cf(cf(&store.db, SNAPSHOTS_CF).unwrap(), snapshot_key)
            .unwrap()
            .unwrap();
        let snapshot_record =
            EncryptedSnapshotRecord::decode(snapshot_bytes.as_slice()).unwrap();
        assert_eq!(snapshot_record.snapshot_sequence, 1);
        assert_eq!(
            store
                .db
                .iterator_cf(cf(&store.db, OUTBOX_CF).unwrap(), IteratorMode::Start)
                .count(),
            1
        );
        let outbox = store.read_after(0, 10).unwrap();
        assert_eq!(outbox.len(), 1);
        assert_eq!(outbox[0].cursor, 1);
        assert_eq!(outbox[0].event_id, "event-1");
        assert_eq!(
            EventCodec::decode(&outbox[0].payload).unwrap(),
            expected_event
        );
        store.checkpoint(0, 1).unwrap();
        assert_eq!(store.checkpoint(0, 1), Err(OutboxError::CheckpointConflict));
        let audit_key = authorization_audit_storage_key(
            &TenantId::new("tenant-a").unwrap(),
            &CommandId::new("command-1").unwrap(),
        );
        let audit_bytes = store
            .db
            .get_cf(cf(&store.db, AUTHORIZATION_AUDIT_CF).unwrap(), &audit_key)
            .unwrap()
            .unwrap();
        let audit_record =
            EncryptedAuthorizationAuditRecord::decode(audit_bytes.as_slice()).unwrap();
        assert_eq!(audit_record.key_scope, "tenant-a/compliance-audit");
        let audit_plaintext = store
            .crypto
            .decrypt(
                &audit_key,
                &EncryptedPayload {
                    key_scope: KeyScope::new(audit_record.key_scope).unwrap(),
                    key_version: audit_record.key_version,
                    key_epoch: audit_record.key_epoch,
                    algorithm: audit_record.algorithm,
                    nonce: audit_record.nonce,
                    ciphertext: audit_record.ciphertext,
                },
            )
            .unwrap();
        let audit =
            ContractAuthorizationAuditRecord::decode(audit_plaintext.as_slice()).unwrap();
        assert_eq!(audit.actor_id, "actor-1");
        assert_eq!(audit.roles, ["operator"]);
    }

    let reopened =
        RocksDbWorkflowStore::open(config(directory.path()), TestCrypto { fail: false })
            .unwrap();
    let loaded = reopened
        .load(
            &TenantId::new("tenant-a").unwrap(),
            &InstanceId::new("instance-1").unwrap(),
        )
        .unwrap();
    assert!(loaded.events.is_empty());
    assert_eq!(loaded.snapshot.as_ref().unwrap().state.sequence, 1);
    assert_eq!(loaded.version, 1);
    assert!(matches!(
        rehydrate(
            loaded.snapshot.map(|snapshot| snapshot.state),
            &loaded
                .events
                .iter()
                .map(|event| event.event.clone())
                .collect::<Vec<_>>()
        )
        .lifecycle,
        Lifecycle::Active { .. }
    ));
    assert!(matches!(
        reopened.commit(request()).unwrap(),
        CommitOutcome::Duplicate(_)
    ));
}

#[test]
fn history_read_pages_are_snapshot_independent_bounded_and_tenant_scoped() {
    let directory = tempfile::tempdir().unwrap();
    let store =
        RocksDbWorkflowStore::open(config(directory.path()), TestCrypto { fail: false })
            .unwrap();
    let request = request();
    let tenant_id = request.tenant_id.clone();
    let instance_id = request.instance_id.clone();
    store.commit(request).unwrap();

    // Replay reads only the post-snapshot tail, while the history port
    // returns the full committed source stream.
    let loaded = store.load(&tenant_id, &instance_id).unwrap();
    assert_eq!(loaded.version, 1);
    assert!(loaded.events.is_empty());
    let page = store
        .read_history_page(&tenant_id, &instance_id, 0, 1)
        .unwrap();
    assert_eq!(page.watermark, 1);
    assert_eq!(page.events.len(), 1);
    assert_eq!(page.events[0].metadata.sequence, 1);
    assert_eq!(page.next_after_sequence, None);

    let empty = store
        .read_history_page(&TenantId::new("tenant-b").unwrap(), &instance_id, 0, 10)
        .unwrap();
    assert!(empty.events.is_empty());
    assert_eq!(empty.watermark, 0);
    assert_eq!(
        store.read_history_page(&tenant_id, &instance_id, 0, 101),
        Err(StoreError::InvalidHistoryPageSize)
    );
}

#[test]
fn boundary_runtime_projection_leases_and_correlation_survive_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let timer = boundary_subscription(
        "timeout",
        BoundaryTrigger::Timer {
            kind: BoundaryTimerKind::Duration,
            expression: "PT1S".into(),
        },
        Some(TimerSchedule {
            due_at_epoch_ms: 1_100,
            interval_ms: None,
            remaining_firings: Some(1),
        }),
    );
    {
        let store =
            RocksDbWorkflowStore::open(config(directory.path()), TestCrypto { fail: false })
                .unwrap();
        store
            .apply_projection(0, 1, &[BoundaryProjectionMutation::Upsert(timer.clone())])
            .unwrap();
        let claims = store.claim_due_timers(1_100, 1_200, "worker-a", 8).unwrap();
        assert_eq!(claims.len(), 1);
        assert_eq!(claims[0].generation, 0);
        assert_eq!(claims[0].attempts, 1);
    }

    let message = boundary_subscription(
        "message-boundary",
        BoundaryTrigger::Message {
            message_ref: "order.cancelled".into(),
        },
        None,
    );
    let signal = BoundarySignal {
        signal_id: "message-1".into(),
        tenant_id: TenantId::new("tenant-a").unwrap(),
        instance_id: InstanceId::new("instance-1").unwrap(),
        kind: BoundarySignalKind::Message,
        reference: Some("order.cancelled".into()),
        occurred_at_epoch_ms: 1_150,
        authorization_context_ref: "auth-context/message-1".into(),
    };
    {
        let store =
            RocksDbWorkflowStore::open(config(directory.path()), TestCrypto { fail: false })
                .unwrap();
        assert!(
            store
                .claim_due_timers(1_199, 1_300, "worker-b", 8)
                .unwrap()
                .is_empty()
        );
        let reclaimed = store.claim_due_timers(1_200, 1_300, "worker-b", 8).unwrap();
        assert_eq!(reclaimed.len(), 1);
        assert_eq!(reclaimed[0].generation, 0);
        assert_eq!(reclaimed[0].attempts, 2);
        store
            .complete_timer(
                &reclaimed[0],
                TimerDispatchCompletion {
                    next_schedule: None,
                },
            )
            .unwrap();
        store
            .apply_projection(1, 2, &[BoundaryProjectionMutation::Upsert(message)])
            .unwrap();
        assert_eq!(
            store.enqueue_signal(&signal).unwrap(),
            SignalEnqueueOutcome::Enqueued
        );
        let correlations = store
            .claim_correlations(1_150, 1_250, "worker-a", 8, 64)
            .unwrap();
        assert_eq!(correlations.len(), 1);
        assert_eq!(
            correlations[0]
                .subscription
                .as_ref()
                .unwrap()
                .key
                .boundary_event_id
                .as_str(),
            "message-boundary"
        );
        store.complete_correlation(&correlations[0]).unwrap();
    }
    let reopened =
        RocksDbWorkflowStore::open(config(directory.path()), TestCrypto { fail: false })
            .unwrap();
    assert_eq!(reopened.projection_checkpoint().unwrap(), 2);
    assert_eq!(
        reopened.enqueue_signal(&signal).unwrap(),
        SignalEnqueueOutcome::Duplicate
    );
    assert!(
        reopened
            .claim_correlations(2_000, 2_100, "worker-c", 8, 64)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn crypto_failure_leaves_every_column_family_unchanged() {
    let directory = tempfile::tempdir().unwrap();
    let store = RocksDbWorkflowStore::open(config(directory.path()), TestCrypto { fail: true })
        .unwrap();
    assert_eq!(store.commit(request()), Err(StoreError::CryptoUnavailable));
    for name in [
        EVENTS_CF,
        SNAPSHOTS_CF,
        STREAM_META_CF,
        DEDUP_CF,
        OUTBOX_CF,
        IDEMPOTENCY_CF,
        AUTHORIZATION_AUDIT_CF,
        OUTBOX_META_CF,
    ] {
        assert_eq!(
            store
                .db
                .iterator_cf(cf(&store.db, name).unwrap(), IteratorMode::Start)
                .count(),
            0,
            "column family {name} must remain empty"
        );
    }
}

#[test]
fn revoked_runtime_key_is_reported_as_compliance_unavailability() {
    let directory = tempfile::tempdir().unwrap();
    {
        let store =
            RocksDbWorkflowStore::open(config(directory.path()), TestCrypto { fail: false })
                .unwrap();
        assert!(matches!(
            store.commit(request()),
            Ok(CommitOutcome::Committed(_))
        ));
    }

    let store = RocksDbWorkflowStore::open(config(directory.path()), RevokedCrypto).unwrap();
    assert_eq!(
        store.load(
            &TenantId::new("tenant-a").unwrap(),
            &InstanceId::new("instance-1").unwrap()
        ),
        Err(StoreError::DataUnavailableForCompliance {
            key_scope: "tenant-a/operational".into(),
            key_version: "test-key-v1".into(),
            key_epoch: 1,
        })
    );
}

#[test]
fn remote_task_assignment_and_lease_survive_database_restart() {
    let directory = tempfile::tempdir().unwrap();
    let tenant_id = TenantId::new("tenant-a").unwrap();
    let task = RemoteTask {
        task_id: "activation-event-7".into(),
        tenant_id: tenant_id.clone(),
        instance_id: InstanceId::new("instance-7").unwrap(),
        workflow_type: WorkflowType::new("invoice").unwrap(),
        workflow_version: WorkflowVersion::new("3").unwrap(),
        node_id: NodeId::new("send-invoice").unwrap(),
        task_type: "invoice.send".into(),
        activation_event_id: "activation-event-7".into(),
        activation_sequence: 7,
        activated_at_epoch_ms: 1_000,
        correlation_id: CorrelationId::new("correlation-7").unwrap(),
        config_version: ConfigVersion::new("config-7").unwrap(),
        policy_version: PolicyVersion::new("policy-7").unwrap(),
    };
    let request = RemoteTaskClaimRequest {
        tenant_id: tenant_id.clone(),
        task_id: task.task_id.clone(),
        assignment_id: "assignment-7".into(),
        worker_id: "worker-7".into(),
        session_id: "session-7".into(),
        now_epoch_ms: 1_100,
        lease_until_epoch_ms: 2_100,
        assignment_token_digest: vec![7; 32],
    };
    {
        let store =
            RocksDbWorkflowStore::open(config(directory.path()), TestCrypto { fail: false })
                .unwrap();
        let state = store.authoritative_state_storage(1024 * 1024).unwrap();
        let enqueue = store.prepare_remote_task_enqueue(&task).unwrap().unwrap();
        assert_eq!(
            state
                .apply(&enqueue, &raft_limits(), &raft_metadata())
                .unwrap()
                .outcome,
            ApplyOutcome::Applied
        );
        assert_eq!(
            store.ready_remote_tasks(1_100, 10).unwrap(),
            vec![task.clone()]
        );

        let claim = store.prepare_remote_task_claim(&request).unwrap().unwrap();
        assert_eq!(
            state
                .apply(&claim, &raft_limits(), &raft_metadata())
                .unwrap()
                .outcome,
            ApplyOutcome::Applied
        );
        assert!(store.ready_remote_tasks(1_100, 10).unwrap().is_empty());
    }

    let reopened =
        RocksDbWorkflowStore::open(config(directory.path()), TestCrypto { fail: false })
            .unwrap();
    let claim = reopened
        .load_remote_task_claim(&tenant_id, &task.task_id)
        .unwrap()
        .unwrap();
    assert_eq!(claim.assignment_id, request.assignment_id);
    assert_eq!(claim.assignment_token_digest, vec![7; 32]);
    assert!(
        reopened
            .expired_remote_task_claims(2_099, 10)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        reopened.expired_remote_task_claims(2_100, 10).unwrap(),
        vec![claim]
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn raft_state_machine_batch_is_atomic_idempotent_and_snapshot_restorable() {
    let directory = tempfile::tempdir().unwrap();
    let store =
        RocksDbWorkflowStore::open(config(directory.path()), TestCrypto { fail: false })
            .unwrap();
    let raft = store.authoritative_state_storage(1024 * 1024).unwrap();
    let limits = StateMachineLimits {
        max_conditions: 16,
        max_snapshot_bytes: 1024 * 1024,
        snapshot_directory: std::env::temp_dir(),
        max_mutations: 16,
        max_batch_bytes: 64 * 1024,
        append_only_column_families: BTreeSet::from([
            EVENTS_CF.into(),
            COMPENSATION_LEDGER_CF.into(),
            RECONCILIATION_WORK_ITEMS_CF.into(),
            GOVERNANCE_AUDIT_CF.into(),
        ]),
    };
    let storage_key = |column_family: &str, key: &[u8]| StorageKey {
        column_family: column_family.into(),
        key: key.to_vec(),
    };
    let immutable_keys = [
        storage_key(EVENTS_CF, b"tenant/instance/1"),
        storage_key(COMPENSATION_LEDGER_CF, b"tenant/saga/effect/2"),
        storage_key(RECONCILIATION_WORK_ITEMS_CF, b"tenant/reconcile/1"),
        storage_key(GOVERNANCE_AUDIT_CF, b"tenant/command/requester"),
    ];
    let batch = PreparedAtomicBatch::new(
        "abort-command".into(),
        b"tenant/requester/idempotency".to_vec(),
        immutable_keys
            .iter()
            .cloned()
            .map(|storage_key| bpmp_raft_state_machine::Precondition {
                storage_key,
                expected: ExpectedValue::Missing,
            })
            .collect(),
        immutable_keys
            .iter()
            .cloned()
            .zip([
                b"terminated-event".as_slice(),
                b"reconciliation-required".as_slice(),
                b"work-item".as_slice(),
                b"dual-control-audit".as_slice(),
            ])
            .map(|(storage_key, value)| Mutation::Put {
                storage_key,
                value: value.to_vec(),
            })
            .collect(),
        b"committed-version-1".to_vec(),
    );

    let applied = raft.apply(&batch, &limits, &raft_metadata()).unwrap();
    let duplicate = raft.apply(&batch, &limits, &raft_metadata()).unwrap();
    let snapshot = raft.export_snapshot().unwrap();

    assert_eq!(applied.outcome, ApplyOutcome::Applied);
    assert_eq!(duplicate.outcome, ApplyOutcome::Duplicate);
    for key in &immutable_keys {
        assert!(
            store
                .db
                .get_cf(cf(&store.db, &key.column_family).unwrap(), &key.key)
                .unwrap()
                .is_some()
        );
    }

    let later_key = storage_key(RECONCILIATION_WORK_ITEMS_CF, b"tenant/reconcile/later");
    let later = PreparedAtomicBatch::new(
        "later-command".into(),
        b"tenant/requester/later".to_vec(),
        vec![bpmp_raft_state_machine::Precondition {
            storage_key: later_key.clone(),
            expected: ExpectedValue::Missing,
        }],
        vec![Mutation::Put {
            storage_key: later_key.clone(),
            value: b"later".to_vec(),
        }],
        Vec::new(),
    );
    assert_eq!(
        raft.apply(&later, &limits, &raft_metadata())
            .unwrap()
            .outcome,
        ApplyOutcome::Applied
    );
    raft.install_snapshot(&snapshot, &raft_metadata()).unwrap();
    assert!(
        store
            .db
            .get_cf(
                cf(&store.db, &later_key.column_family).unwrap(),
                &later_key.key,
            )
            .unwrap()
            .is_none()
    );
    assert_eq!(
        raft.apply(&batch, &limits, &raft_metadata())
            .unwrap()
            .outcome,
        ApplyOutcome::Duplicate
    );
}

#[test]
fn raft_state_and_applied_metadata_survive_database_restart() {
    let directory = tempfile::tempdir().unwrap();
    let log_id = openraft::LogId::new(openraft::CommittedLeaderId::new(4, 7), 19);
    let metadata = StateMachineMetadata {
        last_applied: Some(log_id),
        membership: openraft::StoredMembership::default(),
    };
    let state_key = StorageKey {
        column_family: STREAM_META_CF.into(),
        key: b"tenant-a/instance-a".to_vec(),
    };
    let batch = PreparedAtomicBatch::new(
        "restart-command".into(),
        b"tenant-a/restart-command".to_vec(),
        vec![bpmp_raft_state_machine::Precondition {
            storage_key: state_key.clone(),
            expected: ExpectedValue::Missing,
        }],
        vec![Mutation::Put {
            storage_key: state_key.clone(),
            value: b"committed-state".to_vec(),
        }],
        b"committed-response".to_vec(),
    );

    {
        let store =
            RocksDbWorkflowStore::open(config(directory.path()), TestCrypto { fail: false })
                .unwrap();
        let raft = store.authoritative_state_storage(1024 * 1024).unwrap();
        assert_eq!(
            raft.apply(&batch, &raft_limits(), &metadata)
                .unwrap()
                .outcome,
            ApplyOutcome::Applied
        );
    }

    let reopened =
        RocksDbWorkflowStore::open(config(directory.path()), TestCrypto { fail: false })
            .unwrap();
    let raft = reopened.authoritative_state_storage(1024 * 1024).unwrap();
    let duplicate_metadata = StateMachineMetadata {
        last_applied: Some(openraft::LogId::new(
            openraft::CommittedLeaderId::new(4, 7),
            20,
        )),
        membership: openraft::StoredMembership::default(),
    };

    assert_eq!(raft.load_metadata().unwrap(), metadata);
    assert_eq!(
        reopened
            .db
            .get_cf(cf(&reopened.db, STREAM_META_CF).unwrap(), &state_key.key)
            .unwrap(),
        Some(b"committed-state".to_vec())
    );
    assert_eq!(
        raft.apply(&batch, &raft_limits(), &duplicate_metadata)
            .unwrap()
            .outcome,
        ApplyOutcome::Duplicate
    );
    assert_eq!(raft.load_metadata().unwrap(), duplicate_metadata);
}

#[test]
fn governance_plan_commits_terminal_event_ledger_work_item_and_audit_atomically() {
    let directory = tempfile::tempdir().unwrap();
    let store =
        RocksDbWorkflowStore::open(config(directory.path()), TestCrypto { fail: false })
            .unwrap();
    let raft = store.authoritative_state_storage(2 * 1024 * 1024).unwrap();
    let ledger = pending_ledger_entry();
    let ledger_batch = store
        .prepare_compensation_ledger_batch(
            &ledger,
            &KeyScope::new("tenant-a/governance").unwrap(),
            &CommandId::new("record-effect").unwrap(),
            b"tenant/record-effect".to_vec(),
        )
        .unwrap();
    assert_eq!(
        raft.apply(&ledger_batch, &raft_limits(), &raft_metadata())
            .unwrap()
            .outcome,
        ApplyOutcome::Applied
    );
    let tenant_id = TenantId::new("tenant-a").unwrap();
    let instance_id = InstanceId::new("instance-1").unwrap();
    assert_eq!(
        store
            .load_pending_compensation_entries(&tenant_id, &instance_id, 1)
            .unwrap(),
        vec![ledger.clone()]
    );
    let plan = governance_plan();
    let governance_batch = store
        .prepare_governance_batch(&plan, b"tenant/governance-command".to_vec())
        .unwrap();

    let response = raft
        .apply(&governance_batch, &raft_limits(), &raft_metadata())
        .unwrap();

    assert_eq!(response.outcome, ApplyOutcome::Applied);
    assert!(
        store
            .load_pending_compensation_entries(&tenant_id, &instance_id, 1)
            .unwrap()
            .is_empty()
    );
    let loaded = store.load(&tenant_id, &instance_id).unwrap();
    assert_eq!(loaded.version, 1);
    assert_eq!(
        loaded.snapshot.unwrap().state.lifecycle,
        Lifecycle::TerminatedForCompliance
    );
    assert_eq!(
        store
            .db
            .iterator_cf(
                cf(&store.db, COMPENSATION_LEDGER_CF).unwrap(),
                IteratorMode::Start,
            )
            .count(),
        2
    );
    assert_eq!(
        store
            .db
            .iterator_cf(
                cf(&store.db, RECONCILIATION_WORK_ITEMS_CF).unwrap(),
                IteratorMode::Start,
            )
            .count(),
        1
    );
    assert_eq!(
        store
            .db
            .iterator_cf(
                cf(&store.db, GOVERNANCE_AUDIT_CF).unwrap(),
                IteratorMode::Start,
            )
            .count(),
        1
    );
}

#[test]
fn ledger_change_after_governance_prepare_prevents_every_governance_effect() {
    let directory = tempfile::tempdir().unwrap();
    let store =
        RocksDbWorkflowStore::open(config(directory.path()), TestCrypto { fail: false })
            .unwrap();
    let raft = store.authoritative_state_storage(2 * 1024 * 1024).unwrap();
    let ledger = pending_ledger_entry();
    let ledger_batch = store
        .prepare_compensation_ledger_batch(
            &ledger,
            &KeyScope::new("tenant-a/governance").unwrap(),
            &CommandId::new("record-effect").unwrap(),
            b"tenant/record-effect".to_vec(),
        )
        .unwrap();
    raft.apply(&ledger_batch, &raft_limits(), &raft_metadata())
        .unwrap();
    let governance_batch = store
        .prepare_governance_batch(&governance_plan(), b"tenant/governance-command".to_vec())
        .unwrap();
    let ledger_key =
        compensation_ledger_storage_key(&TenantId::new("tenant-a").unwrap(), "saga-1", 1, 1);
    store
        .db
        .put_cf(
            cf(&store.db, COMPENSATION_LEDGER_CF).unwrap(),
            ledger_key,
            b"injected-concurrent-change",
        )
        .unwrap();

    let response = raft
        .apply(&governance_batch, &raft_limits(), &raft_metadata())
        .unwrap();

    assert!(matches!(
        response.outcome,
        ApplyOutcome::PreconditionFailed { .. }
    ));
    for family in [EVENTS_CF, RECONCILIATION_WORK_ITEMS_CF, GOVERNANCE_AUDIT_CF] {
        assert_eq!(
            store
                .db
                .iterator_cf(cf(&store.db, family).unwrap(), IteratorMode::Start)
                .count(),
            0,
            "column family {family} must remain unchanged"
        );
    }
}

#[test]
fn secondary_indices_accelerate_signal_broadcast_and_timer_listing_and_clean_up() {
    let directory = tempfile::tempdir().unwrap();
    let store =
        RocksDbWorkflowStore::open(config(directory.path()), TestCrypto { fail: false }).unwrap();
    let tenant_a = TenantId::new("tenant-a").unwrap();
    let tenant_b = TenantId::new("tenant-b").unwrap();

    // Arm 2 signal subscriptions for "order_ready" in tenant-a, 1 in tenant-b, and 2 timers.
    let mutations = vec![
        BoundaryProjectionMutation::Upsert(ProjectedBoundarySubscription {
            key: BoundarySubscriptionKey {
                tenant_id: tenant_a.clone(),
                instance_id: InstanceId::new("inst-1").unwrap(),
                boundary_event_id: NodeId::new("sig-1").unwrap(),
            },
            attached_node_id: NodeId::new("wait-1").unwrap(),
            target_node_id: NodeId::new("next-1").unwrap(),
            cancel_activity: true,
            trigger: BoundaryTrigger::Signal {
                signal_ref: "order_ready".into(),
            },
            armed_at_epoch_ms: 1_000,
            armed_event_id: "ev-s1".into(),
            timer_schedule: None,
            workflow_type: WorkflowType::new("order").unwrap(),
            workflow_version: WorkflowVersion::new("1").unwrap(),
        }),
        BoundaryProjectionMutation::Upsert(ProjectedBoundarySubscription {
            key: BoundarySubscriptionKey {
                tenant_id: tenant_a.clone(),
                instance_id: InstanceId::new("inst-2").unwrap(),
                boundary_event_id: NodeId::new("sig-2").unwrap(),
            },
            attached_node_id: NodeId::new("wait-2").unwrap(),
            target_node_id: NodeId::new("next-2").unwrap(),
            cancel_activity: true,
            trigger: BoundaryTrigger::Signal {
                signal_ref: "order_ready".into(),
            },
            armed_at_epoch_ms: 1_000,
            armed_event_id: "ev-s2".into(),
            timer_schedule: None,
            workflow_type: WorkflowType::new("order").unwrap(),
            workflow_version: WorkflowVersion::new("1").unwrap(),
        }),
        BoundaryProjectionMutation::Upsert(ProjectedBoundarySubscription {
            key: BoundarySubscriptionKey {
                tenant_id: tenant_b.clone(),
                instance_id: InstanceId::new("inst-b1").unwrap(),
                boundary_event_id: NodeId::new("sig-b1").unwrap(),
            },
            attached_node_id: NodeId::new("wait-b").unwrap(),
            target_node_id: NodeId::new("next-b").unwrap(),
            cancel_activity: true,
            trigger: BoundaryTrigger::Signal {
                signal_ref: "order_ready".into(),
            },
            armed_at_epoch_ms: 1_000,
            armed_event_id: "ev-sb1".into(),
            timer_schedule: None,
            workflow_type: WorkflowType::new("order").unwrap(),
            workflow_version: WorkflowVersion::new("1").unwrap(),
        }),
        BoundaryProjectionMutation::Upsert(ProjectedBoundarySubscription {
            key: BoundarySubscriptionKey {
                tenant_id: tenant_a.clone(),
                instance_id: InstanceId::new("inst-1").unwrap(),
                boundary_event_id: NodeId::new("timer-1").unwrap(),
            },
            attached_node_id: NodeId::new("wait-1").unwrap(),
            target_node_id: NodeId::new("escalate").unwrap(),
            cancel_activity: true,
            trigger: BoundaryTrigger::Timer {
                kind: BoundaryTimerKind::Duration,
                expression: "PT1H".into(),
            },
            armed_at_epoch_ms: 1_000,
            armed_event_id: "ev-t1".into(),
            timer_schedule: Some(TimerSchedule {
                due_at_epoch_ms: 5_000,
                interval_ms: None,
                remaining_firings: Some(1),
            }),
            workflow_type: WorkflowType::new("order").unwrap(),
            workflow_version: WorkflowVersion::new("1").unwrap(),
        }),
    ];
    store.apply_projection(0, 4, &mutations).unwrap();

    // Verify secondary index CFs were populated.
    assert_eq!(
        store
            .db
            .iterator_cf(
                cf(&store.db, BOUNDARY_SIGNAL_SUB_INDEX_CF).unwrap(),
                IteratorMode::Start
            )
            .count(),
        3
    );
    assert_eq!(
        store
            .db
            .iterator_cf(
                cf(&store.db, BOUNDARY_TIMER_TENANT_INDEX_CF).unwrap(),
                IteratorMode::Start
            )
            .count(),
        1
    );

    // Broadcast signal in tenant-a hits only tenant-a's 2 instances via secondary index.
    let (matched, enqueued) = store
        .broadcast_signal(
            &tenant_a,
            "bcast-1",
            "order_ready",
            None,
            2_000,
            "auth-ref",
            100,
        )
        .unwrap();
    assert_eq!((matched, enqueued), (2, 2));

    // List active timers in tenant-a via timer tenant index.
    let timers = store.list_active_timers(&tenant_a, None, 10).unwrap();
    assert_eq!(timers.len(), 1);
    assert_eq!(timers[0].boundary_event_id.as_str(), "timer-1");
    assert!(store.list_active_timers(&tenant_b, None, 10).unwrap().is_empty());

    // Disarming inst-1 cleans up BOTH its signal index and its timer tenant index.
    store
        .apply_projection(
            4,
            5,
            &[BoundaryProjectionMutation::RemoveInstance {
                tenant_id: tenant_a.clone(),
                instance_id: InstanceId::new("inst-1").unwrap(),
            }],
        )
        .unwrap();
    assert_eq!(
        store
            .db
            .iterator_cf(
                cf(&store.db, BOUNDARY_SIGNAL_SUB_INDEX_CF).unwrap(),
                IteratorMode::Start
            )
            .count(),
        2
    );
    assert_eq!(
        store
            .db
            .iterator_cf(
                cf(&store.db, BOUNDARY_TIMER_TENANT_INDEX_CF).unwrap(),
                IteratorMode::Start
            )
            .count(),
        0
    );
    assert!(store.list_active_timers(&tenant_a, None, 10).unwrap().is_empty());
}

#[test]
#[allow(clippy::too_many_lines)]
fn lifecycle_maintenance_prunes_snapshots_archives_completed_and_preserves_active_instances() {
    let directory = tempfile::tempdir().unwrap();
    let store =
        RocksDbWorkflowStore::open(config(directory.path()), TestCrypto { fail: false }).unwrap();
    let tenant = TenantId::new("tenant-a").unwrap();

    // 1. Commit an active instance ("active-1") with 2 events and a snapshot at seq 2.
    let mut active_req = request();
    active_req.instance_id = InstanceId::new("active-1").unwrap();
    active_req.command_id = CommandId::new("cmd-active-1").unwrap();
    active_req.idempotency_key = IdempotencyKey::new("idem-active-1").unwrap();
    active_req.authorization_audit.command_id = CommandId::new("cmd-active-1").unwrap();
    active_req.authorization_audit.instance_id = InstanceId::new("active-1").unwrap();
    active_req.authorization_audit.occurred_at_epoch_ms = 1_000;
    let mut ev1 = active_req.events[0].clone();
    ev1.metadata.instance_id = InstanceId::new("active-1").unwrap();
    ev1.metadata.causation_command_id = CommandId::new("cmd-active-1").unwrap();
    ev1.metadata.event_id = "ev-active-1".into();
    ev1.metadata.occurred_at_epoch_ms = 1_000;
    let mut ev2 = ev1.clone();
    ev2.metadata.sequence = 2;
    ev2.metadata.event_id = "ev-active-2".into();
    ev2.metadata.occurred_at_epoch_ms = 1_001;
    ev2.event = DomainEvent::ServiceTaskActivated {
        node_id: NodeId::new("charge").unwrap(),
        task_type: bpmp_domain_core::TaskType::new("payment").unwrap(),
        occurred_at_epoch_ms: 1_001,
    };
    active_req.events = vec![ev1.clone(), ev2.clone()];
    active_req.result.version = 2;
    active_req.result.event_ids = vec!["ev-active-1".into(), "ev-active-2".into()];
    let active_state = rehydrate(None, &[ev1.event, ev2.event]);
    active_req.snapshot = Some(SnapshotEnvelope {
        tenant_id: tenant.clone(),
        instance_id: InstanceId::new("active-1").unwrap(),
        workflow_type: WorkflowType::new("order").unwrap(),
        workflow_version: WorkflowVersion::new("1").unwrap(),
        state: active_state,
        config_version: ConfigVersion::new("cfg-1").unwrap(),
        policy_version: PolicyVersion::new("pol-1").unwrap(),
        encryption_key_scope: KeyScope::new("tenant-a/operational").unwrap(),
    });
    store.commit(active_req).unwrap();

    // 2. Commit a completed instance ("done-1") at t=1_000.
    let mut done_req = request();
    done_req.instance_id = InstanceId::new("done-1").unwrap();
    done_req.command_id = CommandId::new("cmd-done-1").unwrap();
    done_req.idempotency_key = IdempotencyKey::new("idem-done-1").unwrap();
    done_req.authorization_audit.command_id = CommandId::new("cmd-done-1").unwrap();
    done_req.authorization_audit.instance_id = InstanceId::new("done-1").unwrap();
    done_req.authorization_audit.occurred_at_epoch_ms = 1_000;
    let mut done_ev = done_req.events[0].clone();
    done_ev.metadata.instance_id = InstanceId::new("done-1").unwrap();
    done_ev.metadata.causation_command_id = CommandId::new("cmd-done-1").unwrap();
    done_ev.metadata.event_id = "ev-done-1".into();
    done_ev.metadata.occurred_at_epoch_ms = 1_000;
    done_ev.event = DomainEvent::WorkflowCompleted {
        occurred_at_epoch_ms: 1_000,
    };
    let done_state = rehydrate(None, &[done_ev.event.clone()]);
    done_req.events = vec![done_ev];
    done_req.result.version = 1;
    done_req.result.event_ids = vec!["ev-done-1".into()];
    done_req.snapshot = Some(SnapshotEnvelope {
        tenant_id: tenant.clone(),
        instance_id: InstanceId::new("done-1").unwrap(),
        workflow_type: WorkflowType::new("order").unwrap(),
        workflow_version: WorkflowVersion::new("1").unwrap(),
        state: done_state,
        config_version: ConfigVersion::new("cfg-1").unwrap(),
        policy_version: PolicyVersion::new("pol-1").unwrap(),
        encryption_key_scope: KeyScope::new("tenant-a/operational").unwrap(),
    });
    store.commit(done_req).unwrap();

    // Advance outbox checkpoint past all 3 committed events so they are no longer pinned.
    let outbox = store.read_after(0, 10).unwrap();
    assert_eq!(outbox.len(), 3);
    store.checkpoint(0, 3).unwrap();

    // Run lifecycle maintenance at t = 100_000 with TTL = 10_000.
    let report = store
        .run_lifecycle_maintenance(&LifecycleMaintenancePolicy {
            now_epoch_ms: 100_000,
            prune_pre_snapshot_events: true,
            keep_tail_events_before_snapshot: 0,
            completed_instance_ttl_ms: 10_000,
            outbox_retain_tail_records: 1,
            idempotency_ttl_ms: 10_000,
            dedup_ttl_ms: 10_000,
            boundary_signal_ttl_ms: 10_000,
            max_records_per_run: 1_000,
            compact_after_prune: true,
        })
        .unwrap();

    assert!(report.pruned_pre_snapshot_events >= 2);
    assert_eq!(report.archived_completed_instances, 1);
    assert_eq!(report.pruned_completed_snapshots, 1);
    assert_eq!(report.pruned_outbox_records, 2); // 3 - 1 retained tail = 2 pruned
    assert_eq!(report.pruned_idempotency_records, 2);
    assert_eq!(report.pruned_dedup_records, 3);
    assert!(!report.compacted_column_families.is_empty());

    // Archived metadata exists for "done-1", and its live stream was purged.
    let archived = store
        .read_archived_instance_meta(&tenant, &InstanceId::new("done-1").unwrap())
        .unwrap()
        .expect("completed instance must be archived");
    assert_eq!(archived.terminal_kind, "completed");
    assert_eq!(archived.final_sequence, 1);
    assert_eq!(archived.archived_at_epoch_ms, 100_000);
    let done_loaded = store
        .load(&tenant, &InstanceId::new("done-1").unwrap())
        .unwrap();
    assert_eq!(done_loaded.version, 0);
    assert!(done_loaded.snapshot.is_none());

    // Active instance "active-1" is STILL intact and replays cleanly from its snapshot!
    let active_loaded = store
        .load(&tenant, &InstanceId::new("active-1").unwrap())
        .unwrap();
    assert_eq!(active_loaded.version, 2);
    assert!(active_loaded.snapshot.is_some());
    assert!(active_loaded.events.is_empty());
    assert!(
        store
            .read_archived_instance_meta(&tenant, &InstanceId::new("active-1").unwrap())
            .unwrap()
            .is_none()
    );
}
