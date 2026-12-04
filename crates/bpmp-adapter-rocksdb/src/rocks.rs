use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use bpmp_authz_contracts::authorization::v1::{
    AuthorizationAuditRecord as ContractAuthorizationAuditRecord, AuthorizationDecisionType,
};
use bpmp_contracts::storage::v1::{
    BoundarySignalRecord, BoundarySubscriptionRecord, BoundaryTimerScheduleRecord,
    CompensationLedgerRecord, EncryptedAuthorizationAuditRecord, EncryptedEventRecord,
    EncryptedGovernanceRecord, EncryptedSnapshotRecord, GovernanceApprovalAuditRef,
    GovernanceDecisionAuditRecord, OutboxEntry, ReconciliationWorkItemRecord, RemoteTaskRecord,
    RemoteTaskRecordStatus, StoredCommandResult,
};
use bpmp_domain_core::{
    ActorId, BoundaryTimerKind, BoundaryTrigger, CommandId, ConfigVersion, CorrelationId,
    IdempotencyKey, InstanceId, KeyScope, NodeId, PolicyVersion, TenantId, WorkflowType,
    WorkflowVersion,
};
use bpmp_engine::{
    ActiveTimerInfo, BoundaryProjectionMutation, BoundaryRuntimeError, BoundaryRuntimeStorePort,
    BoundarySignal, BoundarySignalKind, BoundarySubscriptionKey, CallActivityRuntimeError,
    CallActivityRuntimeStorePort, ClaimedCorrelation, ClaimedTimer, CommitOutcome, CommitRequest,
    CommittedResult, DeadLetterEntry, DeadLetterReplayError, EventCodec, EventEnvelope,
    GovernanceTransitionPlan, HistoryPage, HistoryReadPort, LoadedInstance, LocalTaskRuntimeError,
    LocalTaskRuntimeStorePort, OutboxError, OutboxRecord, OutboxStorePort,
    ProjectedBoundarySubscription, RemoteTask, RemoteTaskClaim, RemoteTaskClaimRequest,
    RemoteTaskError, SignalBroadcastError, SignalBroadcastStorePort, SignalEnqueueOutcome,
    SnapshotCodec, SnapshotEnvelope, StoreError, TimerDispatchCompletion, TimerSchedule,
    WorkflowStorePort,
};
use bpmp_governance_domain::{CompensationLedgerEntry, CompensationStatus, GovernanceAuditRef};
use bpmp_payload_crypto::{CryptoError, EncryptedPayload, EncryptionContext, PayloadCryptoPort};
use bpmp_raft_state_machine::{
    ApplyOutcome, ApplyResponse, AtomicStateStorage, AtomicStorageError, ExpectedValue, Mutation,
    OutboxAppend, Precondition, PreparedAtomicBatch, StateMachineLimits, StateMachineMetadata,
    StorageKey, value_digest,
};
use prost::Message;
use rocksdb::{
    ColumnFamilyDescriptor, DB, Direction, IteratorMode, Options, WriteBatch, WriteOptions,
};
use serde::ser::{Error as _, SerializeSeq};
use serde::{Deserialize, Serialize};
use thiserror::Error;

const EVENTS_CF: &str = "events";
const SNAPSHOTS_CF: &str = "snapshots";
const STREAM_META_CF: &str = "stream_meta";
const DEDUP_CF: &str = "dedup";
const OUTBOX_CF: &str = "outbox";
const IDEMPOTENCY_CF: &str = "idempotency";
const AUTHORIZATION_AUDIT_CF: &str = "authorization_audit";
const AUTHORIZATION_POLICY_BUNDLES_CF: &str = "authorization_policy_bundles";
const OUTBOX_META_CF: &str = "outbox_meta";
const BOUNDARY_SUBSCRIPTIONS_CF: &str = "boundary_subscriptions";
const BOUNDARY_TIMER_INDEX_CF: &str = "boundary_timer_index";
const BOUNDARY_SIGNALS_CF: &str = "boundary_signals";
const BOUNDARY_SIGNAL_INDEX_CF: &str = "boundary_signal_index";
const BOUNDARY_META_CF: &str = "boundary_meta";
const LOCAL_TASK_META_CF: &str = "local_task_meta";
const REMOTE_TASKS_CF: &str = "remote_tasks";
const REMOTE_TASK_READY_INDEX_CF: &str = "remote_task_ready_index";
const REMOTE_TASK_LEASE_INDEX_CF: &str = "remote_task_lease_index";
const COMPENSATION_LEDGER_CF: &str = "compensation_ledger";
const DEAD_LETTER_REPLAYS_CF: &str = "dead_letter_replays";
const RECONCILIATION_WORK_ITEMS_CF: &str = "reconciliation_work_items";
const GOVERNANCE_AUDIT_CF: &str = "governance_audit";
const RUNTIME_DEPLOYMENT_EVENTS_CF: &str = "runtime_deployment_events";
const RAFT_APPLIED_COMMANDS_CF: &str = "raft_applied_commands";
const RAFT_STATE_META_CF: &str = "raft_state_meta";
pub(crate) const RAFT_LOG_CF: &str = "raft_log";
pub(crate) const RAFT_META_CF: &str = "raft_meta";
const STORAGE_SCHEMA_VERSION: u32 = 1;
const OUTBOX_TAIL_KEY: &[u8] = b"tail";
const OUTBOX_CHECKPOINT_KEY: &[u8] = b"publisher-checkpoint";
const BOUNDARY_PROJECTION_CHECKPOINT_KEY: &[u8] = b"projection-checkpoint";
const LOCAL_TASK_CHECKPOINT_KEY: &[u8] = b"checkpoint";
const CALL_ACTIVITY_CHECKPOINT_KEY: &[u8] = b"call-activity-checkpoint";
const SIGNAL_BROADCAST_CHECKPOINT_KEY: &[u8] = b"signal-broadcast-checkpoint";
const RAFT_STATE_METADATA_KEY: &[u8] = b"metadata";

const fn authoritative_column_families() -> &'static [&'static str] {
    &[
        EVENTS_CF,
        SNAPSHOTS_CF,
        STREAM_META_CF,
        DEDUP_CF,
        OUTBOX_CF,
        IDEMPOTENCY_CF,
        AUTHORIZATION_AUDIT_CF,
        OUTBOX_META_CF,
        BOUNDARY_SUBSCRIPTIONS_CF,
        BOUNDARY_TIMER_INDEX_CF,
        BOUNDARY_SIGNALS_CF,
        BOUNDARY_SIGNAL_INDEX_CF,
        BOUNDARY_META_CF,
        LOCAL_TASK_META_CF,
        REMOTE_TASKS_CF,
        REMOTE_TASK_READY_INDEX_CF,
        REMOTE_TASK_LEASE_INDEX_CF,
        COMPENSATION_LEDGER_CF,
        DEAD_LETTER_REPLAYS_CF,
        RECONCILIATION_WORK_ITEMS_CF,
        GOVERNANCE_AUDIT_CF,
        RUNTIME_DEPLOYMENT_EVENTS_CF,
        RAFT_APPLIED_COMMANDS_CF,
    ]
}

#[derive(Debug, Clone)]
pub struct RocksDbConfig {
    pub path: PathBuf,
    pub max_open_files: i32,
    pub write_buffer_size_bytes: usize,
    pub max_background_jobs: i32,
    pub max_replay_events: usize,
}

#[derive(Debug, Serialize)]
pub struct RocksDbDiagnostics {
    pub background_errors: Option<u64>,
    pub write_stopped: Option<u64>,
    pub pending_compaction_bytes: Option<u64>,
    pub memtable_bytes: Option<u64>,
}

impl RocksDbConfig {
    /// Validates operational `RocksDB` settings supplied by configuration.
    ///
    /// # Errors
    ///
    /// Returns [`RocksDbConfigError`] when a required path/value is empty or non-positive.
    pub fn validate(&self) -> Result<(), RocksDbConfigError> {
        if self.path.as_os_str().is_empty() {
            return Err(RocksDbConfigError::EmptyPath);
        }
        if self.max_open_files <= 0 {
            return Err(RocksDbConfigError::NonPositive("max_open_files"));
        }
        if self.write_buffer_size_bytes == 0 {
            return Err(RocksDbConfigError::NonPositive("write_buffer_size_bytes"));
        }
        if self.max_background_jobs <= 0 {
            return Err(RocksDbConfigError::NonPositive("max_background_jobs"));
        }
        if self.max_replay_events == 0 {
            return Err(RocksDbConfigError::NonPositive("max_replay_events"));
        }
        Ok(())
    }
}

pub struct RocksDbWorkflowStore<C> {
    db: Arc<DB>,
    crypto: C,
    max_replay_events: usize,
    // P0 single-node commits serialize here so version/dedup checks and WriteBatch are atomic.
    commit_lock: Arc<Mutex<()>>,
    raft_log_lock: Arc<Mutex<()>>,
    authorization_bundle_lock: Arc<Mutex<()>>,
}

#[derive(Clone)]
pub struct RocksDbAtomicStateStorage {
    db: Arc<DB>,
    write_lock: Arc<Mutex<()>>,
    snapshot_column_families: Arc<[String]>,
    max_snapshot_bytes: u64,
}

/// Raw ordered key/value record returned by bounded `RocksDB` scans.
pub type RawKeyValueRecord = (Vec<u8>, Vec<u8>);

impl RocksDbAtomicStateStorage {
    /// Reads one record from the replicated authoritative state on this node.
    ///
    /// The column family must belong to the state-machine snapshot set.
    ///
    /// # Errors
    /// Returns [`AtomicStorageError`] when the column family is outside the authoritative set or `RocksDB` fails.
    pub fn get(&self, key: &StorageKey) -> Result<Option<Vec<u8>>, AtomicStorageError> {
        if !self
            .snapshot_column_families
            .iter()
            .any(|name| name == &key.column_family)
        {
            return Err(AtomicStorageError(
                "column family is outside authoritative state".into(),
            ));
        }
        self.db
            .get_cf(raft_cf(&self.db, &key.column_family)?, &key.key)
            .map_err(raft_unavailable)
    }

    /// Reads a bounded, ordered set of authoritative records under a key prefix.
    ///
    /// # Errors
    /// Returns [`AtomicStorageError`] for an invalid scope/bound, an unknown column family, or a `RocksDB` read failure.
    pub fn scan_prefix(
        &self,
        column_family: &str,
        prefix: &[u8],
        limit: usize,
    ) -> Result<Vec<RawKeyValueRecord>, AtomicStorageError> {
        if limit == 0
            || limit > 100_000
            || !self
                .snapshot_column_families
                .iter()
                .any(|name| name == column_family)
        {
            return Err(AtomicStorageError(
                "authoritative scan scope or limit is invalid".into(),
            ));
        }
        let family = raft_cf(&self.db, column_family)?;
        let mut records = Vec::with_capacity(limit.min(1024));
        for item in self
            .db
            .iterator_cf(family, IteratorMode::From(prefix, Direction::Forward))
        {
            let (key, value) = item.map_err(raft_unavailable)?;
            if !key.starts_with(prefix) {
                break;
            }
            if records.len() == limit {
                return Err(AtomicStorageError(
                    "authoritative scan exceeded its record bound".into(),
                ));
            }
            records.push((key.to_vec(), value.to_vec()));
        }
        Ok(records)
    }
}

#[derive(Debug)]
pub enum WorkflowCommitPreparation {
    AlreadyCommitted(CommittedResult),
    Proposal(PreparedAtomicBatch),
}

impl<C: PayloadCryptoPort> RocksDbWorkflowStore<C> {
    /// Persists the latest signature-verified authorization bundle for a tenant.
    /// The synchronous local write completes before the Kafka consumer ACKs the publication.
    ///
    /// # Errors
    /// Returns [`StoreError`] when the bundle is invalid, regresses a version, conflicts with an existing sequence, or storage fails.
    pub fn persist_verified_authorization_bundle(
        &self,
        bundle: &bpmp_authz_contracts::authorization::v1::AuthorizationPolicyBundle,
        raw: &[u8],
    ) -> Result<Vec<u8>, StoreError> {
        use bpmp_authz_contracts::authorization::v1::AuthorizationPolicyBundle;

        if bundle.tenant_id.is_empty() || bundle.bundle_sequence == 0 || raw.is_empty() {
            return Err(StoreError::CorruptData(
                "verified authorization bundle identity is invalid".into(),
            ));
        }
        if AuthorizationPolicyBundle::decode(raw)
            .map_err(|error| StoreError::CorruptData(error.to_string()))?
            != *bundle
            || bundle.encode_to_vec() != raw
        {
            return Err(StoreError::CorruptData(
                "authorization bundle bytes do not match verified bundle".into(),
            ));
        }
        let _guard = self
            .authorization_bundle_lock
            .lock()
            .map_err(|error| StoreError::Unavailable(error.to_string()))?;
        let family = cf(&self.db, AUTHORIZATION_POLICY_BUNDLES_CF)?;
        if let Some(current_raw) = self
            .db
            .get_cf(family, bundle.tenant_id.as_bytes())
            .map_err(unavailable)?
        {
            let current = AuthorizationPolicyBundle::decode(current_raw.as_ref())
                .map_err(|error| StoreError::CorruptData(error.to_string()))?;
            if current.tenant_id != bundle.tenant_id {
                return Err(StoreError::CorruptData(
                    "authorization bundle tenant key does not match value".into(),
                ));
            }
            if current.bundle_sequence > bundle.bundle_sequence {
                return Ok(current_raw.clone());
            }
            if current.bundle_sequence == bundle.bundle_sequence {
                return if current.content_hash == bundle.content_hash {
                    Ok(current_raw.clone())
                } else {
                    Err(StoreError::CorruptData(
                        "authorization bundle sequence was reused with different content".into(),
                    ))
                };
            }
            if current.catalog_version > bundle.catalog_version
                || current.revoke_epoch > bundle.revoke_epoch
            {
                return Err(StoreError::CorruptData(
                    "authorization bundle catalog or revoke epoch regressed".into(),
                ));
            }
        }
        let mut options = WriteOptions::default();
        options.set_sync(true);
        self.db
            .put_cf_opt(family, bundle.tenant_id.as_bytes(), raw, &options)
            .map_err(unavailable)?;
        Ok(raw.to_vec())
    }

    /// Visits persisted policy bundles before the Engine begins serving commands.
    ///
    /// # Errors
    /// Returns [`StoreError`] when storage is unavailable, persisted bytes are corrupt, the restore bound is exceeded, or the visitor fails.
    pub fn visit_authorization_policy_bundles(
        &self,
        mut visit: impl FnMut(&[u8]) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        let family = cf(&self.db, AUTHORIZATION_POLICY_BUNDLES_CF)?;
        let mut count = 0usize;
        for item in self.db.iterator_cf(family, IteratorMode::Start) {
            let (tenant_id, raw) = item.map_err(unavailable)?;
            count += 1;
            if count > 100_000 {
                return Err(StoreError::Unavailable(
                    "authorization policy bundle count exceeds the restore limit".into(),
                ));
            }
            let bundle =
                bpmp_authz_contracts::authorization::v1::AuthorizationPolicyBundle::decode(
                    raw.as_ref(),
                )
                .map_err(|error| StoreError::CorruptData(error.to_string()))?;
            if tenant_id.as_ref() != bundle.tenant_id.as_bytes() {
                return Err(StoreError::CorruptData(
                    "authorization bundle tenant key does not match value".into(),
                ));
            }
            visit(raw.as_ref())?;
        }
        Ok(())
    }

    /// Reads native storage health counters without scanning workflow events.
    ///
    /// # Errors
    /// Returns [`StoreError`] when `RocksDB` cannot read its diagnostic properties.
    pub fn diagnostics(&self) -> Result<BTreeMap<String, RocksDbDiagnostics>, StoreError> {
        let mut result = BTreeMap::new();
        for name in authoritative_column_families().iter().copied().chain([
            RAFT_LOG_CF,
            RAFT_META_CF,
            RAFT_STATE_META_CF,
        ]) {
            let family = cf(&self.db, name)?;
            let property = |key| {
                self.db
                    .property_int_value_cf(family, key)
                    .map_err(unavailable)
            };
            result.insert(
                name.to_owned(),
                RocksDbDiagnostics {
                    background_errors: property("rocksdb.background-errors")?,
                    write_stopped: property("rocksdb.is-write-stopped")?,
                    pending_compaction_bytes: property(
                        "rocksdb.estimate-pending-compaction-bytes",
                    )?,
                    memtable_bytes: property("rocksdb.cur-size-all-mem-tables")?,
                },
            );
        }
        Ok(result)
    }

    /// Creates a consistent native checkpoint in a new directory outside the live DB.
    ///
    /// # Errors
    /// Returns [`StoreError`] for unsafe paths, existing destinations or storage failures.
    pub fn create_checkpoint(&self, destination: &std::path::Path) -> Result<(), StoreError> {
        let source = std::fs::canonicalize(self.db.path())
            .map_err(|error| StoreError::Unavailable(error.to_string()))?;
        let parent = destination
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        let parent = std::fs::canonicalize(parent)
            .map_err(|error| StoreError::Unavailable(error.to_string()))?;
        let name = destination.file_name().ok_or_else(|| {
            StoreError::Unavailable("checkpoint destination requires a directory name".into())
        })?;
        let target = parent.join(name);
        if target.starts_with(source) || target.exists() {
            return Err(StoreError::Unavailable(
                "checkpoint destination must be new and outside the live database".into(),
            ));
        }
        rocksdb::checkpoint::Checkpoint::new(&self.db)
            .map_err(unavailable)?
            .create_checkpoint(target)
            .map_err(unavailable)
    }

    /// Opens the authoritative local `RocksDB` with all required column families.
    ///
    /// # Errors
    ///
    /// Returns [`RocksDbOpenError`] when configuration is invalid or `RocksDB` cannot open.
    #[allow(clippy::needless_pass_by_value)]
    pub fn open(config: RocksDbConfig, crypto: C) -> Result<Self, RocksDbOpenError> {
        config.validate()?;
        let mut options = Options::default();
        options.create_if_missing(true);
        options.create_missing_column_families(true);
        options.set_max_open_files(config.max_open_files);
        options.set_write_buffer_size(config.write_buffer_size_bytes);
        options.set_max_background_jobs(config.max_background_jobs);
        let descriptors = [
            EVENTS_CF,
            SNAPSHOTS_CF,
            STREAM_META_CF,
            DEDUP_CF,
            OUTBOX_CF,
            IDEMPOTENCY_CF,
            AUTHORIZATION_AUDIT_CF,
            AUTHORIZATION_POLICY_BUNDLES_CF,
            OUTBOX_META_CF,
            BOUNDARY_SUBSCRIPTIONS_CF,
            BOUNDARY_TIMER_INDEX_CF,
            BOUNDARY_SIGNALS_CF,
            BOUNDARY_SIGNAL_INDEX_CF,
            BOUNDARY_META_CF,
            LOCAL_TASK_META_CF,
            REMOTE_TASKS_CF,
            REMOTE_TASK_READY_INDEX_CF,
            REMOTE_TASK_LEASE_INDEX_CF,
            COMPENSATION_LEDGER_CF,
            DEAD_LETTER_REPLAYS_CF,
            RECONCILIATION_WORK_ITEMS_CF,
            GOVERNANCE_AUDIT_CF,
            RUNTIME_DEPLOYMENT_EVENTS_CF,
            RAFT_APPLIED_COMMANDS_CF,
            RAFT_STATE_META_CF,
            RAFT_LOG_CF,
            RAFT_META_CF,
        ]
        .into_iter()
        .map(|name| {
            let mut family_options = Options::default();
            family_options.set_write_buffer_size(config.write_buffer_size_bytes);
            ColumnFamilyDescriptor::new(name, family_options)
        });
        let db = DB::open_cf_descriptors(&options, &config.path, descriptors)
            .map_err(|error| RocksDbOpenError::Open(error.to_string()))?;
        Ok(Self {
            db: Arc::new(db),
            crypto,
            max_replay_events: config.max_replay_events,
            commit_lock: Arc::new(Mutex::new(())),
            raft_log_lock: Arc::new(Mutex::new(())),
            authorization_bundle_lock: Arc::new(Mutex::new(())),
        })
    }

    /// Creates the local durable apply half of the `OpenRaft` state machine.
    ///
    /// `max_snapshot_bytes` is resolved from versioned operational configuration;
    /// snapshots fail closed before unbounded memory growth.
    ///
    /// # Errors
    ///
    /// Returns [`AtomicStorageError`] for a zero snapshot bound.
    pub fn authoritative_state_storage(
        &self,
        max_snapshot_bytes: u64,
    ) -> Result<RocksDbAtomicStateStorage, AtomicStorageError> {
        if max_snapshot_bytes == 0 {
            return Err(AtomicStorageError(
                "max_snapshot_bytes must be positive".into(),
            ));
        }
        Ok(RocksDbAtomicStateStorage {
            db: Arc::clone(&self.db),
            write_lock: Arc::clone(&self.commit_lock),
            snapshot_column_families: Arc::from(
                authoritative_column_families()
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>(),
            ),
            max_snapshot_bytes,
        })
    }

    /// Reads immutable deployment records replicated through Engine Raft.
    ///
    /// # Errors
    /// Returns [`StoreError`] when the bounded scan fails or its scope/bound is invalid.
    pub fn read_runtime_deployment_records(
        &self,
        prefix: &[u8],
        limit: usize,
    ) -> Result<Vec<RawKeyValueRecord>, StoreError> {
        self.authoritative_state_storage(u64::MAX)
            .and_then(|storage| storage.scan_prefix(RUNTIME_DEPLOYMENT_EVENTS_CF, prefix, limit))
            .map_err(|error| StoreError::Unavailable(error.to_string()))
    }

    /// Prepares an append-only deployment intent or acknowledgement for Raft.
    /// Returns `None` when an identical record has already been applied locally.
    ///
    /// # Errors
    /// Returns [`StoreError`] when identity is invalid, the key is already bound to different bytes, or storage fails.
    pub fn prepare_runtime_deployment_record(
        &self,
        command_id: &str,
        key: Vec<u8>,
        value: Vec<u8>,
    ) -> Result<Option<PreparedAtomicBatch>, StoreError> {
        if command_id.trim().is_empty() || key.is_empty() || value.is_empty() {
            return Err(StoreError::Unavailable(
                "runtime deployment record identity is invalid".into(),
            ));
        }
        let family = cf(&self.db, RUNTIME_DEPLOYMENT_EVENTS_CF)?;
        if let Some(existing) = self.db.get_cf(family, &key).map_err(unavailable)? {
            if existing.as_ref() == value {
                return Ok(None);
            }
            return Err(StoreError::CorruptData(
                "runtime deployment record key is already bound to different content".into(),
            ));
        }
        let mut scope = b"runtime-deployment/".to_vec();
        scope.extend_from_slice(command_id.as_bytes());
        let mut preconditions = Vec::with_capacity(1);
        add_missing_precondition(
            &mut preconditions,
            RUNTIME_DEPLOYMENT_EVENTS_CF,
            key.clone(),
        );
        Ok(Some(PreparedAtomicBatch::new(
            command_id.to_owned(),
            scope,
            preconditions,
            vec![put_mutation(RUNTIME_DEPLOYMENT_EVENTS_CF, key, value)],
            Vec::new(),
        )))
    }

    /// Creates the persistent `OpenRaft` log half backed by this node's `RocksDB`.
    #[must_use]
    pub fn raft_log_storage(&self) -> crate::RocksDbRaftLogStorage {
        crate::RocksDbRaftLogStorage::new(Arc::clone(&self.db), Arc::clone(&self.raft_log_lock))
    }

    /// Prepares one complete workflow commit for authoritative Raft proposal.
    ///
    /// Encryption and all reads used to construct compare-and-set preconditions
    /// happen before proposal. Followers only validate and apply these exact
    /// ciphertext bytes; they never call KMS, network, clock, or random sources.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] when the request is inconsistent, encryption is
    /// unavailable, durable precondition state is corrupt, or a bounded sequence
    /// cannot be represented.
    pub fn prepare_workflow_batch(
        &self,
        request: &CommitRequest,
    ) -> Result<WorkflowCommitPreparation, StoreError> {
        request.validate_authorization_audit()?;
        validate_sequences(request)?;
        if let Some(result) = self.load_result(
            &request.tenant_id,
            &request.actor_id,
            &request.idempotency_key,
            &request.command_id,
        )? {
            return Ok(WorkflowCommitPreparation::AlreadyCommitted(result));
        }
        let prepared_events = prepare_encrypted_events(&self.crypto, request)?;
        let prepared_snapshot = prepare_encrypted_snapshot(&self.crypto, request)?;
        let prepared_audit = prepare_encrypted_authorization_audit(&self.crypto, request)?;
        // Read the shared cursor and all CAS inputs from one local state boundary;
        // encryption stays outside the lock and consensus is never awaited here.
        let _guard = self
            .commit_lock
            .lock()
            .map_err(|error| StoreError::Unavailable(error.to_string()))?;
        build_prepared_workflow_batch(
            &self.db,
            request,
            prepared_events,
            prepared_snapshot,
            prepared_audit,
        )
        .map(WorkflowCommitPreparation::Proposal)
    }

    /// Interprets a committed Raft state-machine response as the workflow-store
    /// contract expected by the engine.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] for response corruption, an idempotency conflict,
    /// or a failed authoritative compare-and-set.
    pub fn resolve_workflow_apply(
        &self,
        request: &CommitRequest,
        response: &ApplyResponse,
    ) -> Result<CommitOutcome, StoreError> {
        if response.command_id != request.command_id.as_str() {
            return Err(StoreError::CorruptData(
                "Raft response command identity does not match request".into(),
            ));
        }
        match response.outcome {
            ApplyOutcome::Applied | ApplyOutcome::Duplicate => {
                let stored = StoredCommandResult::decode(response.response_payload.as_slice())
                    .map_err(|error| StoreError::CorruptData(error.to_string()))?;
                if stored.command_id != request.command_id.as_str() {
                    return Err(StoreError::CorruptData(
                        "Raft response payload command identity does not match request".into(),
                    ));
                }
                let result = stored_result(stored)?;
                if matches!(response.outcome, ApplyOutcome::Applied) {
                    Ok(CommitOutcome::Committed(result))
                } else {
                    Ok(CommitOutcome::Duplicate(result))
                }
            }
            ApplyOutcome::PreconditionFailed { .. } | ApplyOutcome::Rejected { .. } => {
                if let Some(result) = self.load_result(
                    &request.tenant_id,
                    &request.actor_id,
                    &request.idempotency_key,
                    &request.command_id,
                )? {
                    return Ok(CommitOutcome::Duplicate(result));
                }
                let actual = read_version(&self.db, &request.tenant_id, &request.instance_id)?;
                if actual != request.expected_version {
                    return Err(StoreError::VersionConflict {
                        expected: request.expected_version,
                        actual,
                    });
                }
                Err(StoreError::Unavailable(
                    "authoritative workflow precondition failed".into(),
                ))
            }
        }
    }

    /// Materializes an engine-approved governance plan into exact bytes for one
    /// `OpenRaft` log entry. All randomness (encryption nonce) is resolved before
    /// proposal; followers apply these bytes unchanged.
    ///
    /// # Errors
    ///
    /// Fails closed when ledger state changed, scope is inconsistent, crypto is
    /// unavailable, or a bounded sequence cannot be represented.
    #[allow(clippy::too_many_lines)]
    pub fn prepare_governance_batch(
        &self,
        plan: &GovernanceTransitionPlan,
        idempotency_scope: Vec<u8>,
    ) -> Result<PreparedAtomicBatch, StoreError> {
        if idempotency_scope.is_empty()
            || plan.event.metadata.sequence != plan.snapshot.state.sequence
            || plan.event.metadata.tenant_id != plan.snapshot.tenant_id
            || plan.event.metadata.instance_id != plan.snapshot.instance_id
            || plan.event.metadata.encryption_key_scope != plan.snapshot.encryption_key_scope
            || plan.ledger_updates.len() != plan.decision.work_items.len()
        {
            return Err(StoreError::InvalidGovernanceTransition(
                "plan scope, sequence, key scope, or obligation count is inconsistent".into(),
            ));
        }
        let bpmp_domain_core::DomainEvent::WorkflowTerminatedForCompliance {
            policy_id,
            request_digest,
            reason_code,
            reconciliation_count,
            ..
        } = &plan.event.event
        else {
            return Err(StoreError::InvalidGovernanceTransition(
                "plan does not contain the compliance terminal event".into(),
            ));
        };
        if request_digest != &plan.decision.request_digest
            || usize::try_from(*reconciliation_count).ok() != Some(plan.decision.work_items.len())
        {
            return Err(StoreError::InvalidGovernanceTransition(
                "terminal event is not bound to the governance decision".into(),
            ));
        }

        let tenant = &plan.event.metadata.tenant_id;
        let instance = &plan.event.metadata.instance_id;
        let key_scope = &plan.event.metadata.encryption_key_scope;
        let command = &plan.event.metadata.causation_command_id;
        let expected_version = plan.event.metadata.sequence.checked_sub(1).ok_or_else(|| {
            StoreError::InvalidGovernanceTransition(
                "terminal event sequence must be positive".into(),
            )
        })?;
        let event_key = event_storage_key(tenant, instance, plan.event.metadata.sequence);
        let encrypted_event = self
            .crypto
            .encrypt(
                EncryptionContext {
                    key_scope,
                    associated_data: &event_key,
                },
                &EventCodec::encode(&plan.event),
            )
            .map_err(|_| StoreError::CryptoUnavailable)?;
        let snapshot_key = snapshot_storage_key(tenant, instance);
        let encrypted_snapshot = self
            .crypto
            .encrypt(
                EncryptionContext {
                    key_scope,
                    associated_data: &snapshot_key,
                },
                &SnapshotCodec::encode(&plan.snapshot),
            )
            .map_err(|_| StoreError::CryptoUnavailable)?;

        let mut preconditions = Vec::new();
        let mut mutations = Vec::new();
        add_current_value_precondition(
            &mut preconditions,
            STREAM_META_CF,
            stream_meta_key(tenant, instance),
            Some(expected_version.to_be_bytes().as_slice()).filter(|_| expected_version > 0),
        );
        add_missing_precondition(&mut preconditions, EVENTS_CF, event_key.clone());
        let dedup_key = dedup_storage_key(tenant, &plan.event.metadata.event_id);
        add_missing_precondition(&mut preconditions, DEDUP_CF, dedup_key.clone());
        add_current_db_precondition(
            &self.db,
            &mut preconditions,
            SNAPSHOTS_CF,
            snapshot_key.clone(),
        )?;

        let outbox_appends = vec![OutboxAppend {
            tenant_id: tenant.to_string(),
            instance_id: instance.to_string(),
            sequence: plan.event.metadata.sequence,
            event_id: plan.event.metadata.event_id.clone(),
        }];

        mutations.push(Mutation::Put {
            storage_key: raft_storage_key(EVENTS_CF, event_key),
            value: encrypted_record(encrypted_event).encode_to_vec(),
        });
        mutations.push(Mutation::Put {
            storage_key: raft_storage_key(DEDUP_CF, dedup_key),
            value: Vec::new(),
        });
        mutations.push(Mutation::Put {
            storage_key: raft_storage_key(SNAPSHOTS_CF, snapshot_key),
            value: EncryptedSnapshotRecord {
                storage_schema_version: STORAGE_SCHEMA_VERSION,
                snapshot_sequence: plan.snapshot.state.sequence,
                key_scope: encrypted_snapshot.key_scope.to_string(),
                key_version: encrypted_snapshot.key_version,
                key_epoch: encrypted_snapshot.key_epoch,
                algorithm: encrypted_snapshot.algorithm,
                nonce: encrypted_snapshot.nonce,
                ciphertext: encrypted_snapshot.ciphertext,
            }
            .encode_to_vec(),
        });
        mutations.push(Mutation::Put {
            storage_key: raft_storage_key(STREAM_META_CF, stream_meta_key(tenant, instance)),
            value: plan.event.metadata.sequence.to_be_bytes().to_vec(),
        });

        for update in &plan.ledger_updates {
            let previous_sequence = update.ledger_sequence.checked_sub(1).ok_or_else(|| {
                StoreError::InvalidGovernanceTransition(
                    "ledger update sequence must follow a pending record".into(),
                )
            })?;
            let previous_key = compensation_ledger_storage_key(
                tenant,
                &update.saga_ref,
                update.effect_sequence,
                previous_sequence,
            );
            let previous_bytes = self
                .db
                .get_cf(cf(&self.db, COMPENSATION_LEDGER_CF)?, &previous_key)
                .map_err(unavailable)?
                .ok_or_else(|| {
                    StoreError::InvalidGovernanceTransition(format!(
                        "pending ledger record {} is missing",
                        update.ledger_entry_id
                    ))
                })?;
            let previous = decrypt_governance_record(&self.crypto, &previous_key, &previous_bytes)
                .and_then(|bytes| {
                    CompensationLedgerRecord::decode(bytes.as_slice())
                        .map_err(|error| StoreError::CorruptData(error.to_string()))
                })?;
            validate_pending_ledger_record(&previous, update, previous_sequence)?;
            preconditions.push(bpmp_raft_state_machine::Precondition {
                storage_key: raft_storage_key(COMPENSATION_LEDGER_CF, previous_key),
                expected: ExpectedValue::Digest(value_digest(&previous_bytes)),
            });
            let update_key = compensation_ledger_storage_key(
                tenant,
                &update.saga_ref,
                update.effect_sequence,
                update.ledger_sequence,
            );
            add_missing_precondition(
                &mut preconditions,
                COMPENSATION_LEDGER_CF,
                update_key.clone(),
            );
            let record = compensation_record(update, "RECONCILIATION_REQUIRED");
            mutations.push(Mutation::Put {
                storage_key: raft_storage_key(COMPENSATION_LEDGER_CF, update_key.clone()),
                value: encrypt_governance_record(
                    &self.crypto,
                    key_scope,
                    &update_key,
                    &record.encode_to_vec(),
                )?
                .encode_to_vec(),
            });
        }

        for work_item in &plan.decision.work_items {
            let key = reconciliation_storage_key(tenant, &work_item.reconciliation_id);
            add_missing_precondition(
                &mut preconditions,
                RECONCILIATION_WORK_ITEMS_CF,
                key.clone(),
            );
            let record = ReconciliationWorkItemRecord {
                tenant_id: work_item.tenant_id.clone(),
                instance_id: work_item.instance_id.clone(),
                reconciliation_id: work_item.reconciliation_id.clone(),
                ledger_entry_id: work_item.ledger_entry_id.clone(),
                side_effect_type: work_item.side_effect_type.clone(),
                target_system: work_item.target_system.clone(),
                handler_ref: work_item.handler_ref.clone(),
                opaque_operation_ref: work_item.opaque_operation_ref.clone(),
                deadline_epoch_ms: work_item.deadline_epoch_ms,
                status: "OPEN".into(),
            };
            mutations.push(Mutation::Put {
                storage_key: raft_storage_key(RECONCILIATION_WORK_ITEMS_CF, key.clone()),
                value: encrypt_governance_record(
                    &self.crypto,
                    key_scope,
                    &key,
                    &record.encode_to_vec(),
                )?
                .encode_to_vec(),
            });
        }

        let audit_key = governance_audit_storage_key(tenant, command);
        add_missing_precondition(&mut preconditions, GOVERNANCE_AUDIT_CF, audit_key.clone());
        let audit = GovernanceDecisionAuditRecord {
            tenant_id: tenant.to_string(),
            instance_id: instance.to_string(),
            command_id: command.to_string(),
            policy_id: policy_id.clone(),
            request_digest: plan.decision.request_digest.to_vec(),
            reason_code: reason_code.clone(),
            requester: Some(governance_audit_ref(&plan.decision.requester_audit)),
            approvers: plan
                .decision
                .approver_audits
                .iter()
                .map(governance_audit_ref)
                .collect(),
            occurred_at_epoch_ms: plan.event.metadata.occurred_at_epoch_ms,
        };
        mutations.push(Mutation::Put {
            storage_key: raft_storage_key(GOVERNANCE_AUDIT_CF, audit_key.clone()),
            value: encrypt_governance_record(
                &self.crypto,
                key_scope,
                &audit_key,
                &audit.encode_to_vec(),
            )?
            .encode_to_vec(),
        });

        let result = StoredCommandResult {
            command_id: command.to_string(),
            version: plan.event.metadata.sequence,
            event_ids: vec![plan.event.metadata.event_id.clone()],
            config_version: plan.event.metadata.config_version.to_string(),
            policy_version: plan.event.metadata.policy_version.to_string(),
        };
        Ok(PreparedAtomicBatch::new_with_outbox(
            command.to_string(),
            idempotency_scope,
            preconditions,
            mutations,
            outbox_appends,
            result.encode_to_vec(),
        ))
    }

    /// Prepares one append-only compensation-ledger record for Raft proposal.
    /// External side-effect completion and compensation progress use this same
    /// path; direct local writes are intentionally not exposed.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] for invalid scope, crypto failure, or an empty
    /// command/idempotency identity.
    pub fn prepare_compensation_ledger_batch(
        &self,
        entry: &CompensationLedgerEntry,
        operational_key_scope: &KeyScope,
        command_id: &CommandId,
        idempotency_scope: Vec<u8>,
    ) -> Result<PreparedAtomicBatch, StoreError> {
        if entry.tenant_id.trim().is_empty()
            || entry.instance_id.trim().is_empty()
            || entry.saga_ref.trim().is_empty()
            || entry.ledger_entry_id.trim().is_empty()
            || entry.opaque_operation_ref.trim().is_empty()
            || idempotency_scope.is_empty()
        {
            return Err(StoreError::InvalidGovernanceTransition(
                "compensation ledger entry or command identity is incomplete".into(),
            ));
        }
        let tenant = TenantId::new(entry.tenant_id.clone()).map_err(|error| {
            StoreError::InvalidGovernanceTransition(format!("invalid ledger tenant: {error}"))
        })?;
        InstanceId::new(entry.instance_id.clone()).map_err(|error| {
            StoreError::InvalidGovernanceTransition(format!("invalid ledger instance: {error}"))
        })?;
        let key = compensation_ledger_storage_key(
            &tenant,
            &entry.saga_ref,
            entry.effect_sequence,
            entry.ledger_sequence,
        );
        let status = compensation_status_name(entry.status);
        let encrypted = encrypt_governance_record(
            &self.crypto,
            operational_key_scope,
            &key,
            &compensation_record(entry, status).encode_to_vec(),
        )?;
        Ok(PreparedAtomicBatch::new(
            command_id.to_string(),
            idempotency_scope,
            vec![bpmp_raft_state_machine::Precondition {
                storage_key: raft_storage_key(COMPENSATION_LEDGER_CF, key.clone()),
                expected: ExpectedValue::Missing,
            }],
            vec![Mutation::Put {
                storage_key: raft_storage_key(COMPENSATION_LEDGER_CF, key),
                value: encrypted.encode_to_vec(),
            }],
            entry.ledger_entry_id.as_bytes().to_vec(),
        ))
    }

    /// Loads the latest pending compensation entry for each ledger identity in
    /// one tenant-scoped workflow instance.
    ///
    /// The scan is streaming and the retained identity set is bounded by
    /// `max_entries`. Historical versions never count as additional pending
    /// effects.
    ///
    /// # Errors
    ///
    /// Fails closed for zero bounds, corrupt/encrypted records, or when the
    /// configured pending-entry bound is exceeded.
    pub fn load_pending_compensation_entries(
        &self,
        tenant_id: &TenantId,
        instance_id: &InstanceId,
        max_entries: usize,
    ) -> Result<Vec<CompensationLedgerEntry>, StoreError> {
        if max_entries == 0 {
            return Err(StoreError::InvalidGovernanceTransition(
                "pending compensation bound must be positive".into(),
            ));
        }
        let prefix = compensation_tenant_prefix(tenant_id);
        let iterator = self.db.iterator_cf(
            cf(&self.db, COMPENSATION_LEDGER_CF)?,
            IteratorMode::From(&prefix, Direction::Forward),
        );
        let mut latest = BTreeMap::<String, CompensationLedgerEntry>::new();
        for item in iterator {
            let (key, value) = item.map_err(unavailable)?;
            if !key.starts_with(&prefix) {
                break;
            }
            let plaintext = decrypt_governance_record(&self.crypto, key.as_ref(), &value)?;
            let record = CompensationLedgerRecord::decode(plaintext.as_slice())
                .map_err(|error| StoreError::CorruptData(error.to_string()))?;
            if record.tenant_id != tenant_id.as_str() || record.instance_id != instance_id.as_str()
            {
                continue;
            }
            let status = match record.status.as_str() {
                "PENDING" => CompensationStatus::Pending,
                "COMPENSATED" => CompensationStatus::Compensated,
                "RECONCILIATION_REQUIRED" => CompensationStatus::ReconciliationRequired,
                _ => {
                    return Err(StoreError::CorruptData(
                        "compensation ledger status is invalid".into(),
                    ));
                }
            };
            let candidate = CompensationLedgerEntry {
                tenant_id: record.tenant_id,
                instance_id: record.instance_id,
                saga_ref: record.saga_ref,
                ledger_entry_id: record.ledger_entry_id,
                effect_sequence: record.effect_sequence,
                ledger_sequence: record.ledger_sequence,
                side_effect_type: record.side_effect_type,
                target_system: record.target_system,
                handler_ref: record.handler_ref,
                opaque_operation_ref: record.opaque_operation_ref,
                idempotency_key: record.idempotency_key,
                status,
                updated_at_epoch_ms: record.updated_at_epoch_ms,
            };
            let replace = latest
                .get(&candidate.ledger_entry_id)
                .is_none_or(|current| candidate.ledger_sequence > current.ledger_sequence);
            if replace {
                latest.insert(candidate.ledger_entry_id.clone(), candidate);
            }
            if latest.len() > max_entries {
                return Err(StoreError::InvalidGovernanceTransition(format!(
                    "pending compensation identity count exceeds configured bound {max_entries}"
                )));
            }
        }
        Ok(latest
            .into_values()
            .filter(|entry| entry.status == CompensationStatus::Pending)
            .collect())
    }

    fn load_result(
        &self,
        tenant_id: &TenantId,
        actor_id: &ActorId,
        idempotency_key: &IdempotencyKey,
        command_id: &CommandId,
    ) -> Result<Option<CommittedResult>, StoreError> {
        let key = idempotency_storage_key(tenant_id, actor_id, idempotency_key);
        let bytes = self
            .db
            .get_cf(cf(&self.db, IDEMPOTENCY_CF)?, key)
            .map_err(unavailable)?;
        let Some(bytes) = bytes else {
            return Ok(None);
        };
        let stored = StoredCommandResult::decode(bytes.as_slice())
            .map_err(|error| StoreError::CorruptData(error.to_string()))?;
        if stored.command_id != command_id.as_str() {
            return Err(StoreError::IdempotencyConflict);
        }
        Ok(Some(stored_result(stored)?))
    }
}

impl<C> RocksDbWorkflowStore<C> {
    /// Prepares an idempotent ready-task insertion for Raft replication.
    /// Prepares a durable remote-task enqueue with duplicate detection.
    ///
    /// # Errors
    /// Returns [`RemoteTaskError`] for invalid activation or unavailable/corrupt storage.
    pub fn prepare_remote_task_enqueue(
        &self,
        task: &RemoteTask,
    ) -> Result<Option<PreparedAtomicBatch>, RemoteTaskError> {
        validate_remote_task(task)?;
        let storage_key = remote_task_storage_key(&task.tenant_id, &task.task_id);
        if let Some(bytes) = self
            .db
            .get_cf(remote_tasks_cf(&self.db)?, &storage_key)
            .map_err(remote_store_error)?
        {
            let existing = decode_remote_task_record(&bytes)?;
            return if remote_task_from_record(&existing)? == *task {
                Ok(None)
            } else {
                Err(RemoteTaskError::Conflict)
            };
        }
        let record = remote_task_record(task);
        let ready_index = remote_task_due_index_key(record.available_at_epoch_ms, &storage_key);
        let command_id = format!("remote-enqueue:{}:{}", task.tenant_id, task.task_id);
        Ok(Some(PreparedAtomicBatch::new(
            command_id,
            remote_operation_scope(b"enqueue", &storage_key, 0),
            vec![
                missing_precondition(REMOTE_TASKS_CF, storage_key.clone()),
                missing_precondition(REMOTE_TASK_READY_INDEX_CF, ready_index.clone()),
            ],
            vec![
                put_mutation(REMOTE_TASKS_CF, storage_key, record.encode_to_vec()),
                put_mutation(REMOTE_TASK_READY_INDEX_CF, ready_index, Vec::new()),
            ],
            Vec::new(),
        )))
    }

    /// Reads a bounded ordered ready-task page.
    /// Reads a bounded ordered set of available remote tasks.
    ///
    /// # Errors
    /// Returns [`RemoteTaskError`] for invalid bounds or unavailable/corrupt storage.
    pub fn ready_remote_tasks(
        &self,
        now_epoch_ms: u64,
        limit: usize,
    ) -> Result<Vec<RemoteTask>, RemoteTaskError> {
        if limit == 0 {
            return Err(RemoteTaskError::InvalidRequest);
        }
        let mut tasks = Vec::with_capacity(limit);
        for item in self
            .db
            .iterator_cf(remote_task_ready_index_cf(&self.db)?, IteratorMode::Start)
        {
            if tasks.len() == limit {
                break;
            }
            let (index_key, _) = item.map_err(remote_store_error)?;
            let (available_at, storage_key) = split_remote_due_index_key(index_key.as_ref())?;
            if available_at > now_epoch_ms {
                break;
            }
            let bytes = self
                .db
                .get_cf(remote_tasks_cf(&self.db)?, storage_key)
                .map_err(remote_store_error)?
                .ok_or_else(|| {
                    RemoteTaskError::Store("remote ready index references a missing task".into())
                })?;
            let record = decode_remote_task_record(&bytes)?;
            if remote_status(&record)? != RemoteTaskRecordStatus::Ready
                || record.available_at_epoch_ms != available_at
            {
                return Err(RemoteTaskError::Store(
                    "remote ready index and task record disagree".into(),
                ));
            }
            tasks.push(remote_task_from_record(&record)?);
        }
        Ok(tasks)
    }

    /// Prepares one compare-and-set lease acquisition.
    /// Prepares a compare-and-set assignment and durable lease.
    ///
    /// # Errors
    /// Returns [`RemoteTaskError`] for invalid claim, conflict or storage failure.
    pub fn prepare_remote_task_claim(
        &self,
        request: &RemoteTaskClaimRequest,
    ) -> Result<Option<PreparedAtomicBatch>, RemoteTaskError> {
        validate_remote_claim_request(request)?;
        let storage_key = remote_task_storage_key(&request.tenant_id, &request.task_id);
        let Some(bytes) = self
            .db
            .get_cf(remote_tasks_cf(&self.db)?, &storage_key)
            .map_err(remote_store_error)?
        else {
            return Ok(None);
        };
        let mut record = decode_remote_task_record(&bytes)?;
        if remote_status(&record)? != RemoteTaskRecordStatus::Ready
            || record.available_at_epoch_ms > request.now_epoch_ms
        {
            return Ok(None);
        }
        let ready_index = remote_task_due_index_key(record.available_at_epoch_ms, &storage_key);
        let ready_bytes = self
            .db
            .get_cf(remote_task_ready_index_cf(&self.db)?, &ready_index)
            .map_err(remote_store_error)?
            .ok_or_else(|| RemoteTaskError::Store("remote ready task has no ready index".into()))?;
        record.attempts = record
            .attempts
            .checked_add(1)
            .ok_or(RemoteTaskError::InvalidRequest)?;
        record.lease_version = record
            .lease_version
            .checked_add(1)
            .ok_or(RemoteTaskError::InvalidRequest)?;
        record.status = RemoteTaskRecordStatus::Leased.into();
        record.assignment_id.clone_from(&request.assignment_id);
        record.worker_id.clone_from(&request.worker_id);
        record.session_id.clone_from(&request.session_id);
        record.lease_until_epoch_ms = request.lease_until_epoch_ms;
        record
            .assignment_token_digest
            .clone_from(&request.assignment_token_digest);
        let lease_index = remote_task_due_index_key(record.lease_until_epoch_ms, &storage_key);
        Ok(Some(PreparedAtomicBatch::new(
            request.assignment_id.clone(),
            remote_operation_scope(b"claim", &storage_key, record.lease_version),
            vec![
                digest_precondition(REMOTE_TASKS_CF, storage_key.clone(), &bytes),
                digest_precondition(
                    REMOTE_TASK_READY_INDEX_CF,
                    ready_index.clone(),
                    &ready_bytes,
                ),
                missing_precondition(REMOTE_TASK_LEASE_INDEX_CF, lease_index.clone()),
            ],
            vec![
                put_mutation(REMOTE_TASKS_CF, storage_key, record.encode_to_vec()),
                delete_mutation(REMOTE_TASK_READY_INDEX_CF, ready_index),
                put_mutation(REMOTE_TASK_LEASE_INDEX_CF, lease_index, Vec::new()),
            ],
            Vec::new(),
        )))
    }

    /// Loads the current durable assignment for a tenant-scoped task.
    ///
    /// # Errors
    /// Returns [`RemoteTaskError`] when the task record cannot be read or decoded.
    pub fn load_remote_task_claim(
        &self,
        tenant_id: &TenantId,
        task_id: &str,
    ) -> Result<Option<RemoteTaskClaim>, RemoteTaskError> {
        let key = remote_task_storage_key(tenant_id, task_id);
        self.db
            .get_cf(remote_tasks_cf(&self.db)?, key)
            .map_err(remote_store_error)?
            .map(|bytes| {
                let record = decode_remote_task_record(&bytes)?;
                if remote_status(&record)? == RemoteTaskRecordStatus::Leased {
                    remote_claim_from_record(&record).map(Some)
                } else {
                    Ok(None)
                }
            })
            .transpose()
            .map(Option::flatten)
    }

    /// Prepares completion fenced by the original task lease.
    ///
    /// # Errors
    /// Returns [`RemoteTaskError`] for stale assignment or storage failure.
    pub fn prepare_remote_task_complete(
        &self,
        claim: &RemoteTaskClaim,
    ) -> Result<PreparedAtomicBatch, RemoteTaskError> {
        self.prepare_remote_task_terminal_mutation(claim, None, false)
    }

    /// Prepares a fenced retry or dead-letter transition.
    ///
    /// # Errors
    /// Returns [`RemoteTaskError`] for invalid retry time, stale lease or storage failure.
    pub fn prepare_remote_task_failure(
        &self,
        claim: &RemoteTaskClaim,
        retry_at_epoch_ms: u64,
        dead_letter: bool,
    ) -> Result<PreparedAtomicBatch, RemoteTaskError> {
        if !dead_letter && retry_at_epoch_ms <= claim.task.activated_at_epoch_ms {
            return Err(RemoteTaskError::InvalidRequest);
        }
        self.prepare_remote_task_terminal_mutation(
            claim,
            (!dead_letter).then_some(retry_at_epoch_ms),
            dead_letter,
        )
    }

    fn prepare_remote_task_terminal_mutation(
        &self,
        claim: &RemoteTaskClaim,
        retry_at_epoch_ms: Option<u64>,
        dead_letter: bool,
    ) -> Result<PreparedAtomicBatch, RemoteTaskError> {
        let storage_key = remote_task_storage_key(&claim.task.tenant_id, &claim.task.task_id);
        let bytes = self
            .db
            .get_cf(remote_tasks_cf(&self.db)?, &storage_key)
            .map_err(remote_store_error)?
            .ok_or(RemoteTaskError::NotFound)?;
        let mut record = decode_remote_task_record(&bytes)?;
        validate_remote_lease(&record, claim)?;
        let lease_index = remote_task_due_index_key(record.lease_until_epoch_ms, &storage_key);
        let lease_bytes = self
            .db
            .get_cf(remote_task_lease_index_cf(&self.db)?, &lease_index)
            .map_err(remote_store_error)?
            .ok_or_else(|| RemoteTaskError::Store("remote lease index is missing".into()))?;
        let (operation, status) = if let Some(retry_at) = retry_at_epoch_ms {
            record.available_at_epoch_ms = retry_at;
            (b"retry".as_slice(), RemoteTaskRecordStatus::Ready)
        } else if dead_letter {
            (
                b"dead-letter".as_slice(),
                RemoteTaskRecordStatus::DeadLettered,
            )
        } else {
            (b"complete".as_slice(), RemoteTaskRecordStatus::Completed)
        };
        record.status = status.into();
        record.lease_until_epoch_ms = 0;
        let mut preconditions = vec![
            digest_precondition(REMOTE_TASKS_CF, storage_key.clone(), &bytes),
            digest_precondition(
                REMOTE_TASK_LEASE_INDEX_CF,
                lease_index.clone(),
                &lease_bytes,
            ),
        ];
        let mut mutations = vec![
            put_mutation(REMOTE_TASKS_CF, storage_key.clone(), record.encode_to_vec()),
            delete_mutation(REMOTE_TASK_LEASE_INDEX_CF, lease_index),
        ];
        if status == RemoteTaskRecordStatus::Ready {
            let ready_index = remote_task_due_index_key(record.available_at_epoch_ms, &storage_key);
            preconditions.push(missing_precondition(
                REMOTE_TASK_READY_INDEX_CF,
                ready_index.clone(),
            ));
            mutations.push(put_mutation(
                REMOTE_TASK_READY_INDEX_CF,
                ready_index,
                Vec::new(),
            ));
        }
        Ok(PreparedAtomicBatch::new(
            format!(
                "remote-{}:{}:{}",
                String::from_utf8_lossy(operation),
                claim.assignment_id,
                claim.lease_version
            ),
            remote_operation_scope(operation, &storage_key, claim.lease_version),
            preconditions,
            mutations,
            Vec::new(),
        ))
    }

    /// Reads expired leases in deterministic expiry order.
    /// Reads a bounded set of expired durable task leases.
    ///
    /// # Errors
    /// Returns [`RemoteTaskError`] for invalid bounds or unavailable/corrupt storage.
    pub fn expired_remote_task_claims(
        &self,
        now_epoch_ms: u64,
        limit: usize,
    ) -> Result<Vec<RemoteTaskClaim>, RemoteTaskError> {
        if limit == 0 {
            return Err(RemoteTaskError::InvalidRequest);
        }
        let mut claims = Vec::with_capacity(limit);
        for item in self
            .db
            .iterator_cf(remote_task_lease_index_cf(&self.db)?, IteratorMode::Start)
        {
            if claims.len() == limit {
                break;
            }
            let (index_key, _) = item.map_err(remote_store_error)?;
            let (lease_until, storage_key) = split_remote_due_index_key(index_key.as_ref())?;
            if lease_until > now_epoch_ms {
                break;
            }
            let bytes = self
                .db
                .get_cf(remote_tasks_cf(&self.db)?, storage_key)
                .map_err(remote_store_error)?
                .ok_or_else(|| {
                    RemoteTaskError::Store("remote lease index references a missing task".into())
                })?;
            let record = decode_remote_task_record(&bytes)?;
            if remote_status(&record)? != RemoteTaskRecordStatus::Leased
                || record.lease_until_epoch_ms != lease_until
            {
                return Err(RemoteTaskError::Store(
                    "remote lease index and task record disagree".into(),
                ));
            }
            claims.push(remote_claim_from_record(&record)?);
        }
        Ok(claims)
    }

    /// Prepares a Raft-replicated outbox publisher checkpoint advance.
    ///
    /// # Errors
    /// Returns [`OutboxError`] for checkpoint conflict, out-of-range cursor, or storage failure.
    pub fn prepare_outbox_checkpoint_batch(
        &self,
        expected: u64,
        committed: u64,
    ) -> Result<PreparedAtomicBatch, OutboxError> {
        let current = read_outbox_u64(&self.db, OUTBOX_CHECKPOINT_KEY)?;
        let tail = read_outbox_u64(&self.db, OUTBOX_TAIL_KEY)?;
        if current != expected {
            return Err(OutboxError::CheckpointConflict);
        }
        if committed <= expected || committed > tail {
            return Err(OutboxError::StoreUnavailable(
                "outbox checkpoint is outside the committed range".into(),
            ));
        }
        let mut preconditions = Vec::with_capacity(1);
        add_current_value_precondition(
            &mut preconditions,
            OUTBOX_META_CF,
            OUTBOX_CHECKPOINT_KEY.to_vec(),
            Some(expected.to_be_bytes().as_slice()).filter(|_| expected > 0),
        );
        let command_id = format!("outbox-checkpoint:{expected}:{committed}");
        let scope = format!("outbox-checkpoint/{expected}/{committed}").into_bytes();
        Ok(PreparedAtomicBatch::new(
            command_id,
            scope,
            preconditions,
            vec![put_mutation(
                OUTBOX_META_CF,
                OUTBOX_CHECKPOINT_KEY.to_vec(),
                committed.to_be_bytes().to_vec(),
            )],
            Vec::new(),
        ))
    }

    /// Prepares a Raft-replicated local-task runtime checkpoint advance.
    ///
    /// # Errors
    /// Returns [`LocalTaskRuntimeError`] for checkpoint conflict, out-of-range cursor, or storage failure.
    pub fn prepare_local_task_checkpoint_batch(
        &self,
        expected: u64,
        committed: u64,
    ) -> Result<PreparedAtomicBatch, LocalTaskRuntimeError> {
        let current = read_meta_u64(&self.db, LOCAL_TASK_META_CF, LOCAL_TASK_CHECKPOINT_KEY)
            .map_err(LocalTaskRuntimeError::Store)?;
        let tail = read_outbox_u64(&self.db, OUTBOX_TAIL_KEY)
            .map_err(|error| LocalTaskRuntimeError::Store(error.to_string()))?;
        if current != expected {
            return Err(LocalTaskRuntimeError::CheckpointConflict);
        }
        if committed <= expected || committed > tail {
            return Err(LocalTaskRuntimeError::Store(
                "local task checkpoint is outside the committed outbox range".into(),
            ));
        }
        let mut preconditions = Vec::with_capacity(1);
        add_current_value_precondition(
            &mut preconditions,
            LOCAL_TASK_META_CF,
            LOCAL_TASK_CHECKPOINT_KEY.to_vec(),
            Some(expected.to_be_bytes().as_slice()).filter(|_| expected > 0),
        );
        let command_id = format!("local-task-checkpoint:{expected}:{committed}");
        let scope = format!("local-task-checkpoint/{expected}/{committed}").into_bytes();
        Ok(PreparedAtomicBatch::new(
            command_id,
            scope,
            preconditions,
            vec![put_mutation(
                LOCAL_TASK_META_CF,
                LOCAL_TASK_CHECKPOINT_KEY.to_vec(),
                committed.to_be_bytes().to_vec(),
            )],
            Vec::new(),
        ))
    }

    /// Reads the durable call-activity coordinator checkpoint.
    ///
    /// # Errors
    /// Returns [`CallActivityRuntimeError`] when storage cannot be read.
    pub fn read_call_activity_checkpoint(&self) -> Result<u64, CallActivityRuntimeError> {
        read_meta_u64(&self.db, LOCAL_TASK_META_CF, CALL_ACTIVITY_CHECKPOINT_KEY)
            .map_err(CallActivityRuntimeError::Store)
    }

    /// Prepares a Raft-replicated call-activity coordinator checkpoint advance.
    ///
    /// # Errors
    /// Returns [`CallActivityRuntimeError`] for checkpoint conflict, out-of-range cursor, or storage failure.
    pub fn prepare_call_activity_checkpoint_batch(
        &self,
        expected: u64,
        committed: u64,
    ) -> Result<PreparedAtomicBatch, CallActivityRuntimeError> {
        let current = self.read_call_activity_checkpoint()?;
        let tail = read_outbox_u64(&self.db, OUTBOX_TAIL_KEY)
            .map_err(|error| CallActivityRuntimeError::Store(error.to_string()))?;
        if current != expected {
            return Err(CallActivityRuntimeError::CheckpointConflict);
        }
        if committed <= expected || committed > tail {
            return Err(CallActivityRuntimeError::Store(
                "call activity checkpoint is outside the committed outbox range".into(),
            ));
        }
        let mut preconditions = Vec::with_capacity(1);
        add_current_value_precondition(
            &mut preconditions,
            LOCAL_TASK_META_CF,
            CALL_ACTIVITY_CHECKPOINT_KEY.to_vec(),
            Some(expected.to_be_bytes().as_slice()).filter(|_| expected > 0),
        );
        let command_id = format!("call-activity-checkpoint:{expected}:{committed}");
        let scope = format!("call-activity-checkpoint/{expected}/{committed}").into_bytes();
        Ok(PreparedAtomicBatch::new(
            command_id,
            scope,
            preconditions,
            vec![put_mutation(
                LOCAL_TASK_META_CF,
                CALL_ACTIVITY_CHECKPOINT_KEY.to_vec(),
                committed.to_be_bytes().to_vec(),
            )],
            Vec::new(),
        ))
    }

    /// Reads the durable tenant-wide signal broadcast coordinator checkpoint.
    ///
    /// # Errors
    /// Returns [`SignalBroadcastError`] when storage cannot be read.
    pub fn read_signal_broadcast_checkpoint(&self) -> Result<u64, SignalBroadcastError> {
        read_meta_u64(&self.db, LOCAL_TASK_META_CF, SIGNAL_BROADCAST_CHECKPOINT_KEY)
            .map_err(SignalBroadcastError::Store)
    }

    /// Prepares a Raft-replicated signal broadcast coordinator checkpoint advance.
    ///
    /// # Errors
    /// Returns [`SignalBroadcastError`] for checkpoint conflict, out-of-range cursor, or storage failure.
    pub fn prepare_signal_broadcast_checkpoint_batch(
        &self,
        expected: u64,
        committed: u64,
    ) -> Result<PreparedAtomicBatch, SignalBroadcastError> {
        let current = self.read_signal_broadcast_checkpoint()?;
        let tail = read_outbox_u64(&self.db, OUTBOX_TAIL_KEY)
            .map_err(|error| SignalBroadcastError::Store(error.to_string()))?;
        if current != expected {
            return Err(SignalBroadcastError::CheckpointConflict);
        }
        if committed <= expected || committed > tail {
            return Err(SignalBroadcastError::Store(
                "signal broadcast checkpoint is outside the committed outbox range".into(),
            ));
        }
        let mut preconditions = Vec::with_capacity(1);
        add_current_value_precondition(
            &mut preconditions,
            LOCAL_TASK_META_CF,
            SIGNAL_BROADCAST_CHECKPOINT_KEY.to_vec(),
            Some(expected.to_be_bytes().as_slice()).filter(|_| expected > 0),
        );
        let command_id = format!("signal-broadcast-checkpoint:{expected}:{committed}");
        let scope = format!("signal-broadcast-checkpoint/{expected}/{committed}").into_bytes();
        Ok(PreparedAtomicBatch::new(
            command_id,
            scope,
            preconditions,
            vec![put_mutation(
                LOCAL_TASK_META_CF,
                SIGNAL_BROADCAST_CHECKPOINT_KEY.to_vec(),
                committed.to_be_bytes().to_vec(),
            )],
            Vec::new(),
        ))
    }

    /// Lists active timer subscriptions for a tenant (optionally filtered to one instance).
    ///
    /// # Errors
    /// Returns [`BoundaryRuntimeError`] when storage cannot be read or decoded.
    pub fn list_active_boundary_timers(
        &self,
        tenant_id: &TenantId,
        instance_id: Option<&InstanceId>,
        limit: usize,
    ) -> Result<Vec<ActiveTimerInfo>, BoundaryRuntimeError> {
        let cap = limit.max(1);
        let mut result = Vec::new();
        for item in self
            .db
            .iterator_cf(boundary_subscriptions_cf(&self.db)?, IteratorMode::Start)
        {
            if result.len() >= cap {
                break;
            }
            let (_, value) = item.map_err(boundary_unavailable)?;
            let record = decode_boundary_subscription(value.as_ref())?;
            if record.timer_schedule.is_none() || record.tenant_id != tenant_id.as_str() {
                continue;
            }
            if instance_id.is_some_and(|id| record.instance_id != id.as_str()) {
                continue;
            }
            result.push(ActiveTimerInfo {
                tenant_id: TenantId::new(record.tenant_id).map_err(boundary_identifier_error)?,
                instance_id: InstanceId::new(record.instance_id)
                    .map_err(boundary_identifier_error)?,
                boundary_event_id: NodeId::new(record.boundary_event_id)
                    .map_err(boundary_identifier_error)?,
                attached_node_id: NodeId::new(record.attached_node_id)
                    .map_err(boundary_identifier_error)?,
                due_at_epoch_ms: record.available_at_epoch_ms,
                attempts: record.attempts,
                dead_lettered: record.dead_lettered,
            });
        }
        Ok(result)
    }

    /// Prepares a Raft-replicated batch that reschedules one active timer subscription.
    ///
    /// # Errors
    /// Returns [`BoundaryRuntimeError::TimerNotFound`] when no timer exists for `key`.
    pub fn prepare_boundary_reschedule_timer_batch(
        &self,
        key: &BoundarySubscriptionKey,
        new_due_at_epoch_ms: u64,
    ) -> Result<(PreparedAtomicBatch, u64), BoundaryRuntimeError> {
        let storage_key = boundary_subscription_storage_key(key);
        let current_bytes = self
            .db
            .get_cf(boundary_subscriptions_cf(&self.db)?, &storage_key)
            .map_err(boundary_unavailable)?
            .ok_or(BoundaryRuntimeError::TimerNotFound)?;
        let mut record = decode_boundary_subscription(&current_bytes)?;
        let Some(schedule) = record.timer_schedule.as_mut() else {
            return Err(BoundaryRuntimeError::TimerNotFound);
        };
        let previous = record.available_at_epoch_ms;
        let old_index_key = boundary_due_index_key(previous, &storage_key);
        let new_index_key = boundary_due_index_key(new_due_at_epoch_ms, &storage_key);
        schedule.due_at_epoch_ms = new_due_at_epoch_ms;
        record.available_at_epoch_ms = new_due_at_epoch_ms;
        record.lease_until_epoch_ms = 0;
        record.worker_id.clear();
        record.dead_lettered = false;
        let mut preconditions = Vec::with_capacity(1);
        add_current_value_precondition(
            &mut preconditions,
            BOUNDARY_SUBSCRIPTIONS_CF,
            storage_key.clone(),
            Some(current_bytes.as_slice()),
        );
        let mut scope = b"boundary-timer-reschedule/".to_vec();
        scope.extend_from_slice(&storage_key);
        let batch = PreparedAtomicBatch::new(
            format!(
                "boundary-timer-reschedule:{}:{}:{}:{new_due_at_epoch_ms}",
                key.tenant_id, key.instance_id, key.boundary_event_id
            ),
            scope,
            preconditions,
            vec![
                delete_mutation(BOUNDARY_TIMER_INDEX_CF, old_index_key),
                put_mutation(
                    BOUNDARY_SUBSCRIPTIONS_CF,
                    storage_key,
                    record.encode_to_vec(),
                ),
                put_mutation(BOUNDARY_TIMER_INDEX_CF, new_index_key, Vec::new()),
            ],
            Vec::new(),
        );
        Ok((batch, previous))
    }

    /// Prepares a Raft-replicated batch that fans out a signal to every matching instance in a tenant.
    ///
    /// # Errors
    /// Returns [`BoundaryRuntimeError::SignalBroadcastLimitExceeded`] when matched instances exceed `max_targets`.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_boundary_broadcast_signal_batch(
        &self,
        tenant_id: &TenantId,
        signal_id: &str,
        signal_ref: &str,
        exclude_instance_id: Option<&InstanceId>,
        occurred_at_epoch_ms: u64,
        authorization_context_ref: &str,
        max_targets: usize,
    ) -> Result<(Option<PreparedAtomicBatch>, u32, u32), BoundaryRuntimeError> {
        let mut target_instances = BTreeSet::new();
        for item in self
            .db
            .iterator_cf(boundary_subscriptions_cf(&self.db)?, IteratorMode::Start)
        {
            let (_, value) = item.map_err(boundary_unavailable)?;
            let record = decode_boundary_subscription(value.as_ref())?;
            if record.tenant_id != tenant_id.as_str() {
                continue;
            }
            if exclude_instance_id.is_some_and(|ex| record.instance_id == ex.as_str()) {
                continue;
            }
            if record.trigger_kind == 6 && record.trigger_reference == signal_ref {
                let instance_id = InstanceId::new(record.instance_id)
                    .map_err(boundary_identifier_error)?;
                target_instances.insert(instance_id);
            }
        }
        if target_instances.len() > max_targets {
            return Err(BoundaryRuntimeError::SignalBroadcastLimitExceeded {
                matched: target_instances.len(),
                limit: max_targets,
            });
        }
        let matched = u32::try_from(target_instances.len()).unwrap_or(u32::MAX);
        let mut preconditions = Vec::new();
        let mut mutations = Vec::new();
        let mut enqueued = 0_u32;
        for instance_id in target_instances {
            let per_instance_signal_id = format!("{signal_id}:{instance_id}");
            let key = boundary_signal_storage_key(tenant_id, &per_instance_signal_id);
            if self
                .db
                .get_cf(boundary_signals_cf(&self.db)?, &key)
                .map_err(boundary_unavailable)?
                .is_some()
            {
                continue;
            }
            let signal = BoundarySignal {
                signal_id: per_instance_signal_id,
                tenant_id: tenant_id.clone(),
                instance_id,
                kind: BoundarySignalKind::Signal,
                reference: Some(signal_ref.to_owned()),
                occurred_at_epoch_ms,
                authorization_context_ref: authorization_context_ref.to_owned(),
            };
            let record = signal_to_record(&signal);
            let index_key = boundary_due_index_key(record.available_at_epoch_ms, &key);
            preconditions.push(missing_precondition(BOUNDARY_SIGNALS_CF, key.clone()));
            mutations.push(put_mutation(
                BOUNDARY_SIGNALS_CF,
                key,
                record.encode_to_vec(),
            ));
            mutations.push(put_mutation(
                BOUNDARY_SIGNAL_INDEX_CF,
                index_key,
                Vec::new(),
            ));
            enqueued = enqueued.saturating_add(1);
        }
        if mutations.is_empty() {
            return Ok((None, matched, 0));
        }
        let batch = PreparedAtomicBatch::new(
            format!("boundary-signal-broadcast:{tenant_id}:{signal_id}"),
            format!("boundary-signal-broadcast/{tenant_id}/{signal_id}").into_bytes(),
            preconditions,
            mutations,
            Vec::new(),
        );
        Ok((Some(batch), matched, enqueued))
    }

    /// Prepares a Raft-replicated boundary projection batch.
    ///
    /// # Errors
    /// Returns [`BoundaryRuntimeError`] for checkpoint conflict, non-contiguous progress, or storage failure.
    pub fn prepare_boundary_projection_batch(
        &self,
        expected_checkpoint: u64,
        committed_checkpoint: u64,
        projection_mutations: &[BoundaryProjectionMutation],
    ) -> Result<PreparedAtomicBatch, BoundaryRuntimeError> {
        let current = read_boundary_u64(&self.db, BOUNDARY_PROJECTION_CHECKPOINT_KEY)?;
        if current != expected_checkpoint {
            return Err(BoundaryRuntimeError::ProjectionCheckpointConflict);
        }
        if committed_checkpoint <= expected_checkpoint {
            return Err(BoundaryRuntimeError::NonContiguousProjection);
        }
        let mut preconditions = Vec::new();
        let mut mutations = Vec::new();
        add_current_value_precondition(
            &mut preconditions,
            BOUNDARY_META_CF,
            BOUNDARY_PROJECTION_CHECKPOINT_KEY.to_vec(),
            Some(expected_checkpoint.to_be_bytes().as_slice()).filter(|_| expected_checkpoint > 0),
        );
        for mutation in projection_mutations {
            append_boundary_projection_raft_mutations(&self.db, &mut mutations, mutation)?;
        }
        mutations.push(put_mutation(
            BOUNDARY_META_CF,
            BOUNDARY_PROJECTION_CHECKPOINT_KEY.to_vec(),
            committed_checkpoint.to_be_bytes().to_vec(),
        ));
        Ok(PreparedAtomicBatch::new(
            format!("boundary-projection:{expected_checkpoint}:{committed_checkpoint}"),
            format!("boundary-projection/{expected_checkpoint}/{committed_checkpoint}").into_bytes(),
            preconditions,
            mutations,
            Vec::new(),
        ))
    }

    /// Prepares a Raft-replicated boundary signal enqueue. Returns `None` when
    /// an identical signal is already persisted.
    ///
    /// # Errors
    /// Returns [`BoundaryRuntimeError`] for conflicting signal identity or storage failure.
    pub fn prepare_boundary_enqueue_signal_batch(
        &self,
        signal: &BoundarySignal,
    ) -> Result<Option<PreparedAtomicBatch>, BoundaryRuntimeError> {
        let key = boundary_signal_storage_key(&signal.tenant_id, &signal.signal_id);
        if let Some(bytes) = self
            .db
            .get_cf(boundary_signals_cf(&self.db)?, &key)
            .map_err(boundary_unavailable)?
        {
            let existing = decode_boundary_signal(&bytes)?;
            return if signal_from_record(&existing)? == *signal {
                Ok(None)
            } else {
                Err(BoundaryRuntimeError::SignalConflict)
            };
        }
        let record = signal_to_record(signal);
        let index_key = boundary_due_index_key(record.available_at_epoch_ms, &key);
        let mut scope = b"boundary-signal-enqueue/".to_vec();
        scope.extend_from_slice(&key);
        Ok(Some(PreparedAtomicBatch::new(
            format!("boundary-signal-enqueue:{}:{}", signal.tenant_id, signal.signal_id),
            scope,
            vec![
                missing_precondition(BOUNDARY_SIGNALS_CF, key.clone()),
                missing_precondition(BOUNDARY_SIGNAL_INDEX_CF, index_key.clone()),
            ],
            vec![
                put_mutation(BOUNDARY_SIGNALS_CF, key, record.encode_to_vec()),
                put_mutation(BOUNDARY_SIGNAL_INDEX_CF, index_key, Vec::new()),
            ],
            Vec::new(),
        )))
    }

    /// Prepares a Raft-replicated batch that leases up to `limit` due boundary timers.
    ///
    /// # Errors
    /// Returns [`BoundaryRuntimeError`] on corrupt index/subscription state or storage failure.
    pub fn prepare_boundary_claim_timers_batch(
        &self,
        now_epoch_ms: u64,
        lease_until_epoch_ms: u64,
        worker_id: &str,
        limit: usize,
    ) -> Result<Option<(PreparedAtomicBatch, Vec<ClaimedTimer>)>, BoundaryRuntimeError> {
        let mut preconditions = Vec::new();
        let mut mutations = Vec::new();
        let mut claims = Vec::with_capacity(limit);
        for item in self
            .db
            .iterator_cf(boundary_timer_index_cf(&self.db)?, IteratorMode::Start)
        {
            if claims.len() == limit {
                break;
            }
            let (index_key, _) = item.map_err(boundary_unavailable)?;
            let (available_at, subscription_key) = split_due_index_key(index_key.as_ref())?;
            if available_at > now_epoch_ms {
                break;
            }
            let Some(bytes) = self
                .db
                .get_cf(boundary_subscriptions_cf(&self.db)?, subscription_key)
                .map_err(boundary_unavailable)?
            else {
                return Err(BoundaryRuntimeError::Store(
                    "timer index references a missing subscription".into(),
                ));
            };
            let mut record = decode_boundary_subscription(&bytes)?;
            if record.timer_schedule.is_none() || record.available_at_epoch_ms != available_at {
                return Err(BoundaryRuntimeError::Store(
                    "timer index and subscription disagree".into(),
                ));
            }
            if record.dead_lettered || record.lease_until_epoch_ms > now_epoch_ms {
                continue;
            }
            record.attempts = record.attempts.saturating_add(1);
            record.lease_version = record.lease_version.saturating_add(1);
            record.lease_until_epoch_ms = lease_until_epoch_ms;
            worker_id.clone_into(&mut record.worker_id);
            let subscription = subscription_from_record(&record)?;
            preconditions.push(digest_precondition(
                BOUNDARY_SUBSCRIPTIONS_CF,
                subscription_key.to_vec(),
                &bytes,
            ));
            mutations.push(put_mutation(
                BOUNDARY_SUBSCRIPTIONS_CF,
                subscription_key.to_vec(),
                record.encode_to_vec(),
            ));
            claims.push(ClaimedTimer {
                subscription,
                generation: record.generation,
                attempts: record.attempts,
                lease_version: record.lease_version,
            });
        }
        if claims.is_empty() {
            return Ok(None);
        }
        let first = &claims[0];
        let command_id = format!(
            "boundary-claim-timers:{}:{}:{}:{}",
            worker_id, now_epoch_ms, first.subscription.key.boundary_event_id, first.lease_version
        );
        let scope = format!("boundary-claim-timers/{command_id}").into_bytes();
        Ok(Some((
            PreparedAtomicBatch::new(command_id, scope, preconditions, mutations, Vec::new()),
            claims,
        )))
    }

    /// Prepares a Raft-replicated timer completion or cycle re-arm.
    ///
    /// # Errors
    /// Returns [`BoundaryRuntimeError`] on stale lease or storage failure.
    pub fn prepare_boundary_complete_timer_batch(
        &self,
        claim: &ClaimedTimer,
        completion: TimerDispatchCompletion,
    ) -> Result<PreparedAtomicBatch, BoundaryRuntimeError> {
        let key = boundary_subscription_storage_key(&claim.subscription.key);
        let bytes = self
            .db
            .get_cf(boundary_subscriptions_cf(&self.db)?, &key)
            .map_err(boundary_unavailable)?
            .ok_or(BoundaryRuntimeError::LeaseConflict)?;
        let mut record = decode_boundary_subscription(&bytes)?;
        validate_boundary_timer_claim(&record, claim)?;
        let old_index = boundary_due_index_key(record.available_at_epoch_ms, &key);
        let mut mutations = vec![delete_mutation(BOUNDARY_TIMER_INDEX_CF, old_index)];
        if let Some(schedule) = completion.next_schedule {
            set_record_schedule(&mut record, Some(schedule));
            record.generation = record.generation.saturating_add(1);
            record.attempts = 0;
            record.available_at_epoch_ms = schedule.due_at_epoch_ms;
            record.lease_until_epoch_ms = 0;
            record.worker_id.clear();
            mutations.push(put_mutation(
                BOUNDARY_TIMER_INDEX_CF,
                boundary_due_index_key(schedule.due_at_epoch_ms, &key),
                Vec::new(),
            ));
        } else {
            set_record_schedule(&mut record, None);
            record.lease_until_epoch_ms = 0;
            record.worker_id.clear();
        }
        mutations.push(put_mutation(
            BOUNDARY_SUBSCRIPTIONS_CF,
            key.clone(),
            record.encode_to_vec(),
        ));
        let command_id = format!(
            "boundary-complete-timer:{}:{}:{}:{}",
            claim.subscription.key.tenant_id,
            claim.subscription.key.instance_id,
            claim.subscription.key.boundary_event_id,
            claim.lease_version
        );
        let mut scope = b"boundary-complete-timer/".to_vec();
        scope.extend_from_slice(&key);
        scope.extend_from_slice(&claim.lease_version.to_be_bytes());
        Ok(PreparedAtomicBatch::new(
            command_id,
            scope,
            vec![digest_precondition(BOUNDARY_SUBSCRIPTIONS_CF, key, &bytes)],
            mutations,
            Vec::new(),
        ))
    }

    /// Prepares a Raft-replicated timer failure retry or dead-letter transition.
    ///
    /// # Errors
    /// Returns [`BoundaryRuntimeError`] on stale lease or storage failure.
    pub fn prepare_boundary_fail_timer_batch(
        &self,
        claim: &ClaimedTimer,
        retry_at_epoch_ms: u64,
        dead_letter: bool,
    ) -> Result<PreparedAtomicBatch, BoundaryRuntimeError> {
        let key = boundary_subscription_storage_key(&claim.subscription.key);
        let bytes = self
            .db
            .get_cf(boundary_subscriptions_cf(&self.db)?, &key)
            .map_err(boundary_unavailable)?
            .ok_or(BoundaryRuntimeError::LeaseConflict)?;
        let mut record = decode_boundary_subscription(&bytes)?;
        validate_boundary_timer_claim(&record, claim)?;
        let mut mutations = vec![delete_mutation(
            BOUNDARY_TIMER_INDEX_CF,
            boundary_due_index_key(record.available_at_epoch_ms, &key),
        )];
        record.available_at_epoch_ms = retry_at_epoch_ms;
        record.lease_until_epoch_ms = 0;
        record.worker_id.clear();
        record.dead_lettered = dead_letter;
        if !dead_letter {
            mutations.push(put_mutation(
                BOUNDARY_TIMER_INDEX_CF,
                boundary_due_index_key(retry_at_epoch_ms, &key),
                Vec::new(),
            ));
        }
        mutations.push(put_mutation(
            BOUNDARY_SUBSCRIPTIONS_CF,
            key.clone(),
            record.encode_to_vec(),
        ));
        let command_id = format!(
            "boundary-fail-timer:{}:{}:{}:{}",
            claim.subscription.key.tenant_id,
            claim.subscription.key.instance_id,
            claim.subscription.key.boundary_event_id,
            claim.lease_version
        );
        let mut scope = b"boundary-fail-timer/".to_vec();
        scope.extend_from_slice(&key);
        scope.extend_from_slice(&claim.lease_version.to_be_bytes());
        Ok(PreparedAtomicBatch::new(
            command_id,
            scope,
            vec![digest_precondition(BOUNDARY_SUBSCRIPTIONS_CF, key, &bytes)],
            mutations,
            Vec::new(),
        ))
    }

    /// Prepares a Raft-replicated batch leasing up to `limit` pending boundary signals.
    ///
    /// # Errors
    /// Returns [`BoundaryRuntimeError`] on correlation ambiguity, scan limit, or storage failure.
    pub fn prepare_boundary_claim_correlations_batch(
        &self,
        now_epoch_ms: u64,
        lease_until_epoch_ms: u64,
        worker_id: &str,
        limit: usize,
        max_subscriptions_per_instance: usize,
    ) -> Result<Option<(PreparedAtomicBatch, Vec<ClaimedCorrelation>)>, BoundaryRuntimeError> {
        let mut preconditions = Vec::new();
        let mut mutations = Vec::new();
        let mut claims = Vec::with_capacity(limit);
        for item in self
            .db
            .iterator_cf(boundary_signal_index_cf(&self.db)?, IteratorMode::Start)
        {
            if claims.len() == limit {
                break;
            }
            let (index_key, _) = item.map_err(boundary_unavailable)?;
            let (available_at, signal_key) = split_due_index_key(index_key.as_ref())?;
            if available_at > now_epoch_ms {
                break;
            }
            let Some(bytes) = self
                .db
                .get_cf(boundary_signals_cf(&self.db)?, signal_key)
                .map_err(boundary_unavailable)?
            else {
                return Err(BoundaryRuntimeError::Store(
                    "signal index references a missing record".into(),
                ));
            };
            let mut record = decode_boundary_signal(&bytes)?;
            if record.available_at_epoch_ms != available_at {
                return Err(BoundaryRuntimeError::Store(
                    "signal index and record disagree".into(),
                ));
            }
            if record.completed
                || record.dead_lettered
                || record.lease_until_epoch_ms > now_epoch_ms
            {
                continue;
            }
            let signal = signal_from_record(&record)?;
            let subscription =
                correlate_boundary_subscription(&self.db, &signal, max_subscriptions_per_instance)?;
            record.attempts = record.attempts.saturating_add(1);
            record.lease_version = record.lease_version.saturating_add(1);
            record.lease_until_epoch_ms = lease_until_epoch_ms;
            worker_id.clone_into(&mut record.worker_id);
            preconditions.push(digest_precondition(
                BOUNDARY_SIGNALS_CF,
                signal_key.to_vec(),
                &bytes,
            ));
            mutations.push(put_mutation(
                BOUNDARY_SIGNALS_CF,
                signal_key.to_vec(),
                record.encode_to_vec(),
            ));
            claims.push(ClaimedCorrelation {
                signal,
                subscription,
                attempts: record.attempts,
                lease_version: record.lease_version,
            });
        }
        if claims.is_empty() {
            return Ok(None);
        }
        let first = &claims[0];
        let command_id = format!(
            "boundary-claim-signals:{}:{}:{}:{}",
            worker_id, now_epoch_ms, first.signal.signal_id, first.lease_version
        );
        let scope = format!("boundary-claim-signals/{command_id}").into_bytes();
        Ok(Some((
            PreparedAtomicBatch::new(command_id, scope, preconditions, mutations, Vec::new()),
            claims,
        )))
    }

    /// Prepares a Raft-replicated signal completion batch.
    ///
    /// # Errors
    /// Returns [`BoundaryRuntimeError`] on stale lease or storage failure.
    pub fn prepare_boundary_complete_correlation_batch(
        &self,
        claim: &ClaimedCorrelation,
    ) -> Result<PreparedAtomicBatch, BoundaryRuntimeError> {
        self.prepare_boundary_signal_update_batch(claim, 0, false, true)
    }

    /// Prepares a Raft-replicated signal failure retry or dead-letter batch.
    ///
    /// # Errors
    /// Returns [`BoundaryRuntimeError`] on stale lease or storage failure.
    pub fn prepare_boundary_fail_correlation_batch(
        &self,
        claim: &ClaimedCorrelation,
        retry_at_epoch_ms: u64,
        dead_letter: bool,
    ) -> Result<PreparedAtomicBatch, BoundaryRuntimeError> {
        self.prepare_boundary_signal_update_batch(claim, retry_at_epoch_ms, dead_letter, false)
    }

    fn prepare_boundary_signal_update_batch(
        &self,
        claim: &ClaimedCorrelation,
        retry_at_epoch_ms: u64,
        dead_letter: bool,
        completed: bool,
    ) -> Result<PreparedAtomicBatch, BoundaryRuntimeError> {
        let key = boundary_signal_storage_key(&claim.signal.tenant_id, &claim.signal.signal_id);
        let bytes = self
            .db
            .get_cf(boundary_signals_cf(&self.db)?, &key)
            .map_err(boundary_unavailable)?
            .ok_or(BoundaryRuntimeError::LeaseConflict)?;
        let mut record = decode_boundary_signal(&bytes)?;
        if record.lease_version != claim.lease_version || record.worker_id.is_empty() {
            return Err(BoundaryRuntimeError::LeaseConflict);
        }
        let mut mutations = vec![delete_mutation(
            BOUNDARY_SIGNAL_INDEX_CF,
            boundary_due_index_key(record.available_at_epoch_ms, &key),
        )];
        record.available_at_epoch_ms = retry_at_epoch_ms;
        record.lease_until_epoch_ms = 0;
        record.worker_id.clear();
        record.dead_lettered = dead_letter;
        record.completed = completed;
        if !dead_letter && !completed {
            mutations.push(put_mutation(
                BOUNDARY_SIGNAL_INDEX_CF,
                boundary_due_index_key(retry_at_epoch_ms, &key),
                Vec::new(),
            ));
        }
        mutations.push(put_mutation(
            BOUNDARY_SIGNALS_CF,
            key.clone(),
            record.encode_to_vec(),
        ));
        let op = if completed { "complete" } else { "fail" };
        let command_id = format!(
            "boundary-{op}-signal:{}:{}:{}",
            claim.signal.tenant_id, claim.signal.signal_id, claim.lease_version
        );
        let mut scope = format!("boundary-{op}-signal/").into_bytes();
        scope.extend_from_slice(&key);
        scope.extend_from_slice(&claim.lease_version.to_be_bytes());
        Ok(PreparedAtomicBatch::new(
            command_id,
            scope,
            vec![digest_precondition(BOUNDARY_SIGNALS_CF, key, &bytes)],
            mutations,
            Vec::new(),
        ))
    }

    /// Loads one dead-lettered remote task entry identified by `<tenant_id>/<task_id>`.
    ///
    /// # Errors
    /// Returns [`DeadLetterReplayError`] if the identifier is malformed, missing, or not dead-lettered.
    pub fn load_dead_letter_entry(
        &self,
        dead_letter_id: &str,
    ) -> Result<DeadLetterEntry, DeadLetterReplayError> {
        let Some((raw_tenant, task_id)) = dead_letter_id.split_once('/') else {
            return Err(DeadLetterReplayError::InvalidIdentity);
        };
        let tenant_id =
            TenantId::new(raw_tenant).map_err(|_| DeadLetterReplayError::InvalidIdentity)?;
        if task_id.trim().is_empty() {
            return Err(DeadLetterReplayError::InvalidIdentity);
        }
        let key = remote_task_storage_key(&tenant_id, task_id);
        let bytes = self
            .db
            .get_cf(
                remote_tasks_cf(&self.db)
                    .map_err(|error| DeadLetterReplayError::Store(error.to_string()))?,
                &key,
            )
            .map_err(|error| DeadLetterReplayError::Store(error.to_string()))?
            .ok_or(DeadLetterReplayError::NotFound)?;
        let record = decode_remote_task_record(&bytes)
            .map_err(|error| DeadLetterReplayError::Store(error.to_string()))?;
        let status = remote_status(&record)
            .map_err(|error| DeadLetterReplayError::Store(error.to_string()))?;
        if status != RemoteTaskRecordStatus::DeadLettered {
            return Err(DeadLetterReplayError::NotFound);
        }
        Ok(DeadLetterEntry {
            tenant_id,
            instance_id: record.instance_id,
            failed_node_id: NodeId::new(record.node_id)
                .map_err(|error| DeadLetterReplayError::Store(error.to_string()))?,
            original_event_id: record.activation_event_id,
            payload_reference: format!("remote-task:{dead_letter_id}"),
            attempt_count: record.attempts,
        })
    }

    /// Looks up a previously committed dead-letter replay result.
    ///
    /// # Errors
    /// Returns [`DeadLetterReplayError`] when storage fails or persisted data is corrupt.
    pub fn load_dead_letter_replay_result(
        &self,
        tenant_id: &TenantId,
        dead_letter_id: &str,
        replay_id: &str,
    ) -> Result<Option<NodeId>, DeadLetterReplayError> {
        let Some((raw_tenant, _)) = dead_letter_id.split_once('/') else {
            return Err(DeadLetterReplayError::InvalidIdentity);
        };
        if raw_tenant != tenant_id.as_str() {
            return Err(DeadLetterReplayError::TenantDenied);
        }
        let key = dead_letter_replay_storage_key(dead_letter_id, replay_id);
        let family = cf(&self.db, DEAD_LETTER_REPLAYS_CF)
            .map_err(|error| DeadLetterReplayError::Store(error.to_string()))?;
        let Some(bytes) = self
            .db
            .get_cf(family, &key)
            .map_err(|error| DeadLetterReplayError::Store(error.to_string()))?
        else {
            return Ok(None);
        };
        let raw = String::from_utf8(bytes)
            .map_err(|error| DeadLetterReplayError::Store(error.to_string()))?;
        NodeId::new(raw)
            .map(Some)
            .map_err(|error| DeadLetterReplayError::Store(error.to_string()))
    }

    /// Prepares a Raft-replicated dead-letter replay record.
    ///
    /// # Errors
    /// Returns [`DeadLetterReplayError`] when identity is invalid.
    pub fn prepare_dead_letter_replay_batch(
        &self,
        dead_letter_id: &str,
        replay_id: &str,
        node_id: &NodeId,
    ) -> Result<PreparedAtomicBatch, DeadLetterReplayError> {
        if dead_letter_id.trim().is_empty() || replay_id.trim().is_empty() {
            return Err(DeadLetterReplayError::InvalidIdentity);
        }
        let key = dead_letter_replay_storage_key(dead_letter_id, replay_id);
        let mut scope = b"dead-letter-replay/".to_vec();
        scope.extend_from_slice(&key);
        Ok(PreparedAtomicBatch::new(
            format!("dead-letter-replay:{dead_letter_id}:{replay_id}"),
            scope,
            vec![missing_precondition(DEAD_LETTER_REPLAYS_CF, key.clone())],
            vec![put_mutation(
                DEAD_LETTER_REPLAYS_CF,
                key,
                node_id.as_str().as_bytes().to_vec(),
            )],
            node_id.as_str().as_bytes().to_vec(),
        ))
    }
}

impl<C: PayloadCryptoPort> CallActivityRuntimeStorePort for RocksDbWorkflowStore<C> {
    fn call_activity_checkpoint(&self) -> Result<u64, CallActivityRuntimeError> {
        self.read_call_activity_checkpoint()
    }

    fn checkpoint_call_activity(
        &self,
        expected: u64,
        committed: u64,
    ) -> Result<(), CallActivityRuntimeError> {
        let _guard = self
            .commit_lock
            .lock()
            .map_err(|error| CallActivityRuntimeError::Store(error.to_string()))?;
        let current = self.read_call_activity_checkpoint()?;
        let tail = read_outbox_u64(&self.db, OUTBOX_TAIL_KEY)
            .map_err(|error| CallActivityRuntimeError::Store(error.to_string()))?;
        if current != expected {
            return Err(CallActivityRuntimeError::CheckpointConflict);
        }
        if committed <= expected || committed > tail {
            return Err(CallActivityRuntimeError::Store(
                "call activity checkpoint is outside the committed outbox range".into(),
            ));
        }
        let mut options = WriteOptions::default();
        options.set_sync(true);
        self.db
            .put_cf_opt(
                cf(&self.db, LOCAL_TASK_META_CF)
                    .map_err(|error| CallActivityRuntimeError::Store(error.to_string()))?,
                CALL_ACTIVITY_CHECKPOINT_KEY,
                committed.to_be_bytes(),
                &options,
            )
            .map_err(|error| CallActivityRuntimeError::Store(error.to_string()))
    }
}

impl<C: PayloadCryptoPort> SignalBroadcastStorePort for RocksDbWorkflowStore<C> {
    fn signal_broadcast_checkpoint(&self) -> Result<u64, SignalBroadcastError> {
        self.read_signal_broadcast_checkpoint()
    }

    fn checkpoint_signal_broadcast(
        &self,
        expected: u64,
        committed: u64,
    ) -> Result<(), SignalBroadcastError> {
        let _guard = self
            .commit_lock
            .lock()
            .map_err(|error| SignalBroadcastError::Store(error.to_string()))?;
        let current = self.read_signal_broadcast_checkpoint()?;
        let tail = read_outbox_u64(&self.db, OUTBOX_TAIL_KEY)
            .map_err(|error| SignalBroadcastError::Store(error.to_string()))?;
        if current != expected {
            return Err(SignalBroadcastError::CheckpointConflict);
        }
        if committed <= expected || committed > tail {
            return Err(SignalBroadcastError::Store(
                "signal broadcast checkpoint is outside the committed outbox range".into(),
            ));
        }
        let mut options = WriteOptions::default();
        options.set_sync(true);
        self.db
            .put_cf_opt(
                cf(&self.db, LOCAL_TASK_META_CF)
                    .map_err(|error| SignalBroadcastError::Store(error.to_string()))?,
                SIGNAL_BROADCAST_CHECKPOINT_KEY,
                committed.to_be_bytes(),
                &options,
            )
            .map_err(|error| SignalBroadcastError::Store(error.to_string()))
    }
}

fn dead_letter_replay_storage_key(dead_letter_id: &str, replay_id: &str) -> Vec<u8> {
    let mut key = Vec::new();
    push_component(&mut key, dead_letter_id);
    push_component(&mut key, replay_id);
    key
}

fn append_boundary_projection_raft_mutations(
    db: &DB,
    mutations: &mut Vec<Mutation>,
    mutation: &BoundaryProjectionMutation,
) -> Result<(), BoundaryRuntimeError> {
    match mutation {
        BoundaryProjectionMutation::Upsert(subscription) => {
            let key = boundary_subscription_storage_key(&subscription.key);
            if let Some(bytes) = db
                .get_cf(boundary_subscriptions_cf(db)?, &key)
                .map_err(boundary_unavailable)?
            {
                let existing = decode_boundary_subscription(&bytes)?;
                if existing.timer_schedule.is_some() {
                    mutations.push(delete_mutation(
                        BOUNDARY_TIMER_INDEX_CF,
                        boundary_due_index_key(existing.available_at_epoch_ms, &key),
                    ));
                }
            }
            let record = subscription_to_record(subscription);
            if record.timer_schedule.is_some() {
                mutations.push(put_mutation(
                    BOUNDARY_TIMER_INDEX_CF,
                    boundary_due_index_key(record.available_at_epoch_ms, &key),
                    Vec::new(),
                ));
            }
            mutations.push(put_mutation(
                BOUNDARY_SUBSCRIPTIONS_CF,
                key,
                record.encode_to_vec(),
            ));
        }
        BoundaryProjectionMutation::DisarmBoundary(key) => {
            let storage_key = boundary_subscription_storage_key(key);
            if let Some(bytes) = db
                .get_cf(boundary_subscriptions_cf(db)?, &storage_key)
                .map_err(boundary_unavailable)?
            {
                let record = decode_boundary_subscription(&bytes)?;
                if record.timer_schedule.is_some() {
                    mutations.push(delete_mutation(
                        BOUNDARY_TIMER_INDEX_CF,
                        boundary_due_index_key(record.available_at_epoch_ms, &storage_key),
                    ));
                }
                mutations.push(delete_mutation(BOUNDARY_SUBSCRIPTIONS_CF, storage_key));
            }
        }
        BoundaryProjectionMutation::DisarmAttached {
            tenant_id,
            instance_id,
            attached_node_id,
        } => {
            for (storage_key, record) in scan_boundary_subscriptions(db, tenant_id, instance_id)? {
                if record.attached_node_id == attached_node_id.as_str() {
                    if record.timer_schedule.is_some() {
                        mutations.push(delete_mutation(
                            BOUNDARY_TIMER_INDEX_CF,
                            boundary_due_index_key(record.available_at_epoch_ms, &storage_key),
                        ));
                    }
                    mutations.push(delete_mutation(BOUNDARY_SUBSCRIPTIONS_CF, storage_key));
                }
            }
        }
        BoundaryProjectionMutation::RemoveInstance {
            tenant_id,
            instance_id,
        } => {
            for (storage_key, record) in scan_boundary_subscriptions(db, tenant_id, instance_id)? {
                if record.timer_schedule.is_some() {
                    mutations.push(delete_mutation(
                        BOUNDARY_TIMER_INDEX_CF,
                        boundary_due_index_key(record.available_at_epoch_ms, &storage_key),
                    ));
                }
                mutations.push(delete_mutation(BOUNDARY_SUBSCRIPTIONS_CF, storage_key));
            }
        }
    }
    Ok(())
}

impl<C: PayloadCryptoPort> HistoryReadPort for RocksDbWorkflowStore<C> {
    fn read_history_page(
        &self,
        tenant_id: &TenantId,
        instance_id: &InstanceId,
        after_sequence: u64,
        limit: usize,
    ) -> Result<HistoryPage, StoreError> {
        if !(1..=100).contains(&limit) {
            return Err(StoreError::InvalidHistoryPageSize);
        }
        let watermark = read_version(&self.db, tenant_id, instance_id)?;
        if after_sequence >= watermark {
            return Ok(HistoryPage {
                events: Vec::new(),
                watermark,
                next_after_sequence: None,
            });
        }
        let prefix = stream_prefix(tenant_id, instance_id);
        let start = event_storage_key(tenant_id, instance_id, after_sequence + 1);
        let mut events = Vec::with_capacity(limit);
        let mut previous = after_sequence;
        for item in self.db.iterator_cf(
            cf(&self.db, EVENTS_CF)?,
            IteratorMode::From(&start, Direction::Forward),
        ) {
            let (key, value) = item.map_err(unavailable)?;
            if !key.starts_with(&prefix) {
                break;
            }
            let sequence = sequence_from_event_key(&prefix, key.as_ref())?;
            if sequence > watermark {
                break;
            }
            if previous.checked_add(1) != Some(sequence) {
                return Err(StoreError::CorruptData(
                    "history event sequence has a gap".into(),
                ));
            }
            let record = EncryptedEventRecord::decode(value.as_ref())
                .map_err(|error| StoreError::CorruptData(error.to_string()))?;
            let encrypted = encrypted_payload(record)?;
            let plaintext = self
                .crypto
                .decrypt(key.as_ref(), &encrypted)
                .map_err(|error| map_runtime_payload_read_error(error, &encrypted))?;
            let event = EventCodec::decode(&plaintext)
                .map_err(|error| StoreError::CorruptData(error.to_string()))?;
            if event.metadata.tenant_id != *tenant_id
                || event.metadata.instance_id != *instance_id
                || event.metadata.sequence != sequence
            {
                return Err(StoreError::CorruptData(
                    "history event scope or sequence is invalid".into(),
                ));
            }
            events.push(event);
            previous = sequence;
            if events.len() == limit {
                break;
            }
        }
        if previous < watermark && events.len() < limit {
            return Err(StoreError::CorruptData(
                "history event stream ends before watermark".into(),
            ));
        }
        Ok(HistoryPage {
            events,
            watermark,
            next_after_sequence: (previous < watermark).then_some(previous),
        })
    }
}

impl<C: PayloadCryptoPort> WorkflowStorePort for RocksDbWorkflowStore<C> {
    fn lookup_idempotency(
        &self,
        tenant_id: &TenantId,
        actor_id: &ActorId,
        idempotency_key: &IdempotencyKey,
        command_id: &CommandId,
    ) -> Result<Option<CommittedResult>, StoreError> {
        self.load_result(tenant_id, actor_id, idempotency_key, command_id)
    }

    fn load(
        &self,
        tenant_id: &TenantId,
        instance_id: &InstanceId,
    ) -> Result<LoadedInstance, StoreError> {
        let version = read_version(&self.db, tenant_id, instance_id)?;
        let snapshot = load_snapshot(&self.db, &self.crypto, tenant_id, instance_id)?;
        let snapshot_sequence = snapshot
            .as_ref()
            .map_or(0, |snapshot| snapshot.state.sequence);
        if snapshot_sequence > version {
            return Err(StoreError::CorruptData(
                "snapshot sequence exceeds stream version".into(),
            ));
        }
        let prefix = stream_prefix(tenant_id, instance_id);
        let mut events = Vec::new();
        for item in self.db.iterator_cf(
            cf(&self.db, EVENTS_CF)?,
            IteratorMode::From(&prefix, Direction::Forward),
        ) {
            let (key, value) = item.map_err(unavailable)?;
            if !key.starts_with(&prefix) {
                break;
            }
            let sequence = sequence_from_event_key(&prefix, key.as_ref())?;
            if sequence <= snapshot_sequence {
                continue;
            }
            if events.len() == self.max_replay_events {
                return Err(StoreError::ReplayLimitExceeded {
                    configured_limit: self.max_replay_events,
                });
            }
            let record = EncryptedEventRecord::decode(value.as_ref())
                .map_err(|error| StoreError::CorruptData(error.to_string()))?;
            let encrypted = encrypted_payload(record)?;
            let plaintext = self
                .crypto
                .decrypt(key.as_ref(), &encrypted)
                .map_err(|error| map_runtime_payload_read_error(error, &encrypted))?;
            let event = EventCodec::decode(&plaintext)
                .map_err(|error| StoreError::CorruptData(error.to_string()))?;
            if event.metadata.tenant_id != *tenant_id || event.metadata.instance_id != *instance_id
            {
                return Err(StoreError::CorruptData(
                    "event scope does not match its storage key".into(),
                ));
            }
            events.push(event);
        }
        let replayed_version = snapshot_sequence
            .checked_add(u64::try_from(events.len()).map_err(|error| {
                StoreError::CorruptData(format!("event count cannot fit stream version: {error}"))
            })?)
            .ok_or_else(|| StoreError::CorruptData("stream version overflow".into()))?;
        if replayed_version != version {
            return Err(StoreError::CorruptData(
                "stream metadata version does not match snapshot and tail events".into(),
            ));
        }
        Ok(LoadedInstance {
            snapshot,
            events,
            version,
        })
    }

    fn commit(&self, request: CommitRequest) -> Result<CommitOutcome, StoreError> {
        request.validate_authorization_audit()?;
        validate_sequences(&request)?;
        let prepared = prepare_encrypted_events(&self.crypto, &request)?;
        let prepared_snapshot = prepare_encrypted_snapshot(&self.crypto, &request)?;
        let prepared_audit = prepare_encrypted_authorization_audit(&self.crypto, &request)?;
        let _guard = self
            .commit_lock
            .lock()
            .map_err(|error| StoreError::Unavailable(error.to_string()))?;
        if let Some(result) = self.load_result(
            &request.tenant_id,
            &request.actor_id,
            &request.idempotency_key,
            &request.command_id,
        )? {
            let audit_key =
                authorization_audit_storage_key(&request.tenant_id, &request.command_id);
            if self
                .db
                .get_cf(cf(&self.db, AUTHORIZATION_AUDIT_CF)?, audit_key)
                .map_err(unavailable)?
                .is_none()
            {
                return Err(StoreError::CorruptData(
                    "idempotency result exists without authorization audit".into(),
                ));
            }
            return Ok(CommitOutcome::Duplicate(result));
        }
        let actual = read_version(&self.db, &request.tenant_id, &request.instance_id)?;
        if actual != request.expected_version {
            return Err(StoreError::VersionConflict {
                expected: request.expected_version,
                actual,
            });
        }
        let outbox_tail = read_u64_value(&self.db, OUTBOX_META_CF, OUTBOX_TAIL_KEY)?;
        let batch = build_commit_batch(
            &self.db,
            &request,
            prepared,
            prepared_snapshot,
            prepared_audit,
            outbox_tail,
        )?;
        let mut write_options = WriteOptions::default();
        write_options.set_sync(true);
        self.db
            .write_opt(batch, &write_options)
            .map_err(unavailable)?;
        Ok(CommitOutcome::Committed(request.result))
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct RocksStateSnapshot {
    column_families: Vec<String>,
    records: Vec<RocksStateSnapshotRecord>,
}

#[derive(Debug, Serialize, Deserialize)]
struct RocksStateSnapshotRecord {
    column_family: String,
    key: Vec<u8>,
    value: Vec<u8>,
}

struct SnapshotRecords<'a, 'db> {
    db: &'a DB,
    snapshot: &'a rocksdb::Snapshot<'db>,
    families: &'a [String],
}

impl Serialize for SnapshotRecords<'_, '_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Record<'a> {
            column_family: &'a str,
            key: &'a [u8],
            value: &'a [u8],
        }
        let mut sequence = serializer.serialize_seq(None)?;
        for name in self.families {
            let family = self
                .db
                .cf_handle(name)
                .ok_or_else(|| S::Error::custom("snapshot column family missing"))?;
            for item in self.snapshot.iterator_cf(family, IteratorMode::Start) {
                let (key, value) = item.map_err(S::Error::custom)?;
                sequence.serialize_element(&Record {
                    column_family: name,
                    key: &key,
                    value: &value,
                })?;
            }
        }
        sequence.end()
    }
}

struct BoundedSnapshotWriter {
    bytes: Vec<u8>,
    limit: u64,
}

impl Write for BoundedSnapshotWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() as u64 > self.limit.saturating_sub(self.bytes.len() as u64) {
            return Err(io::Error::other("snapshot exceeds configured byte limit"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl AtomicStateStorage for RocksDbAtomicStateStorage {
    fn load_metadata(&self) -> Result<StateMachineMetadata, AtomicStorageError> {
        let family = raft_cf(&self.db, RAFT_STATE_META_CF)?;
        self.db
            .get_cf(family, RAFT_STATE_METADATA_KEY)
            .map_err(raft_unavailable)?
            .map_or_else(
                || Ok(StateMachineMetadata::default()),
                |bytes| {
                    serde_json::from_slice(&bytes)
                        .map_err(|error| AtomicStorageError(error.to_string()))
                },
            )
    }

    fn persist_metadata(&self, metadata: &StateMachineMetadata) -> Result<(), AtomicStorageError> {
        let _guard = self.write_lock.lock().map_err(raft_lock_error)?;
        let mut write_batch = WriteBatch::default();
        put_raft_state_metadata(&self.db, &mut write_batch, metadata)?;
        sync_raft_write(&self.db, write_batch)
    }

    fn apply(
        &self,
        batch: &PreparedAtomicBatch,
        limits: &StateMachineLimits,
        metadata: &StateMachineMetadata,
    ) -> Result<ApplyResponse, AtomicStorageError> {
        let _guard = self.write_lock.lock().map_err(raft_lock_error)?;
        let mut write_batch = WriteBatch::default();
        put_raft_state_metadata(&self.db, &mut write_batch, metadata)?;
        if let Err(error) = batch.validate(limits) {
            sync_raft_write(&self.db, write_batch)?;
            return Ok(raft_rejected(batch, error.to_string()));
        }
        let applied_cf = raft_cf(&self.db, RAFT_APPLIED_COMMANDS_CF)?;
        if let Some(bytes) = self
            .db
            .get_cf(applied_cf, &batch.idempotency_scope)
            .map_err(raft_unavailable)?
        {
            let previous: ApplyResponse = serde_json::from_slice(&bytes)
                .map_err(|error| AtomicStorageError(error.to_string()))?;
            if previous.command_id == batch.command_id
                && previous.batch_digest == batch.batch_digest
            {
                sync_raft_write(&self.db, write_batch)?;
                return Ok(ApplyResponse {
                    outcome: ApplyOutcome::Duplicate,
                    ..previous
                });
            }
            sync_raft_write(&self.db, write_batch)?;
            return Ok(raft_rejected(batch, "idempotency-scope-conflict".into()));
        }

        for (index, condition) in batch.preconditions.iter().enumerate() {
            let family = raft_cf(&self.db, &condition.storage_key.column_family)?;
            let actual = self
                .db
                .get_cf(family, &condition.storage_key.key)
                .map_err(raft_unavailable)?;
            let satisfied = match (&condition.expected, actual.as_deref()) {
                (ExpectedValue::Missing, None) => true,
                (ExpectedValue::Digest(expected), Some(value)) => value_digest(value) == *expected,
                _ => false,
            };
            if !satisfied {
                sync_raft_write(&self.db, write_batch)?;
                return Ok(ApplyResponse {
                    command_id: batch.command_id.clone(),
                    batch_digest: batch.batch_digest,
                    outcome: ApplyOutcome::PreconditionFailed {
                        condition_index: u32::try_from(index).unwrap_or(u32::MAX),
                    },
                    response_payload: Vec::new(),
                });
            }
        }

        let response = ApplyResponse {
            command_id: batch.command_id.clone(),
            batch_digest: batch.batch_digest,
            outcome: ApplyOutcome::Applied,
            response_payload: batch.response_payload.clone(),
        };
        for mutation in &batch.mutations {
            match mutation {
                Mutation::Put { storage_key, value } => write_batch.put_cf(
                    raft_cf(&self.db, &storage_key.column_family)?,
                    &storage_key.key,
                    value,
                ),
                Mutation::Delete { storage_key } => write_batch.delete_cf(
                    raft_cf(&self.db, &storage_key.column_family)?,
                    &storage_key.key,
                ),
            }
        }
        if !batch.outbox_appends.is_empty() {
            let outbox_cf = raft_cf(&self.db, OUTBOX_CF)?;
            let outbox_meta_cf = raft_cf(&self.db, OUTBOX_META_CF)?;
            let mut outbox_sequence = self
                .db
                .get_cf(outbox_meta_cf, OUTBOX_TAIL_KEY)
                .map_err(raft_unavailable)?
                .map_or(Ok(0_u64), |bytes| {
                    decode_u64_value(Some(bytes.as_slice())).map_err(AtomicStorageError)
                })?;
            for append in &batch.outbox_appends {
                outbox_sequence = outbox_sequence
                    .checked_add(1)
                    .ok_or_else(|| AtomicStorageError("outbox sequence overflow".into()))?;
                let entry = OutboxEntry {
                    tenant_id: append.tenant_id.clone(),
                    instance_id: append.instance_id.clone(),
                    sequence: append.sequence,
                    event_id: append.event_id.clone(),
                    outbox_sequence,
                }
                .encode_to_vec();
                write_batch.put_cf(outbox_cf, outbox_sequence.to_be_bytes(), entry);
            }
            write_batch.put_cf(outbox_meta_cf, OUTBOX_TAIL_KEY, outbox_sequence.to_be_bytes());
        }
        write_batch.put_cf(
            applied_cf,
            &batch.idempotency_scope,
            serde_json::to_vec(&response).map_err(|error| AtomicStorageError(error.to_string()))?,
        );
        sync_raft_write(&self.db, write_batch)?;
        Ok(response)
    }

    fn export_snapshot_with_metadata(
        &self,
    ) -> Result<(Vec<u8>, StateMachineMetadata), AtomicStorageError> {
        #[derive(Serialize)]
        struct Export<'a, 'db> {
            column_families: &'a [String],
            records: SnapshotRecords<'a, 'db>,
        }
        // One MVCC sequence covers every CF and its applied metadata. Export does
        // not hold the write mutex; normal Raft log/apply writes can continue.
        let snapshot = self.db.snapshot();
        let metadata = snapshot
            .get_cf(
                raft_cf(&self.db, RAFT_STATE_META_CF)?,
                RAFT_STATE_METADATA_KEY,
            )
            .map_err(raft_unavailable)?
            .map(|bytes| {
                serde_json::from_slice(&bytes)
                    .map_err(|error| AtomicStorageError(error.to_string()))
            })
            .transpose()?
            .unwrap_or_default();
        let mut writer = BoundedSnapshotWriter {
            bytes: Vec::new(),
            limit: self.max_snapshot_bytes,
        };
        serde_json::to_writer(
            &mut writer,
            &Export {
                column_families: &self.snapshot_column_families,
                records: SnapshotRecords {
                    db: &self.db,
                    snapshot: &snapshot,
                    families: &self.snapshot_column_families,
                },
            },
        )
        .map_err(|error| AtomicStorageError(error.to_string()))?;
        Ok((writer.bytes, metadata))
    }

    fn install_snapshot(
        &self,
        snapshot: &[u8],
        metadata: &StateMachineMetadata,
    ) -> Result<(), AtomicStorageError> {
        if snapshot.len() as u64 > self.max_snapshot_bytes {
            return Err(AtomicStorageError(format!(
                "snapshot exceeds configured byte limit {}",
                self.max_snapshot_bytes
            )));
        }
        let snapshot: RocksStateSnapshot = serde_json::from_slice(snapshot)
            .map_err(|error| AtomicStorageError(error.to_string()))?;
        let configured = self
            .snapshot_column_families
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>();
        let supplied = snapshot
            .column_families
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>();
        if configured != supplied || supplied.len() != snapshot.column_families.len() {
            return Err(AtomicStorageError(
                "snapshot column-family schema mismatch".into(),
            ));
        }
        if snapshot
            .records
            .iter()
            .any(|record| !configured.contains(&record.column_family))
        {
            return Err(AtomicStorageError(
                "snapshot contains an unknown column family".into(),
            ));
        }

        let _guard = self.write_lock.lock().map_err(raft_lock_error)?;
        let mut write_batch = WriteBatch::default();
        let mut current_bytes = 0_u64;
        for family_name in self.snapshot_column_families.iter() {
            let family = raft_cf(&self.db, family_name)?;
            for item in self.db.iterator_cf(family, IteratorMode::Start) {
                let (key, value) = item.map_err(raft_unavailable)?;
                current_bytes = current_bytes
                    .checked_add(key.len() as u64)
                    .and_then(|size| size.checked_add(value.len() as u64))
                    .ok_or_else(|| AtomicStorageError("current state size overflow".into()))?;
                if current_bytes > self.max_snapshot_bytes {
                    return Err(AtomicStorageError(
                        "current state exceeds configured snapshot install bound".into(),
                    ));
                }
                write_batch.delete_cf(family, key);
            }
        }
        for record in snapshot.records {
            write_batch.put_cf(
                raft_cf(&self.db, &record.column_family)?,
                record.key,
                record.value,
            );
        }
        put_raft_state_metadata(&self.db, &mut write_batch, metadata)?;
        sync_raft_write(&self.db, write_batch)
    }
}

impl<C: PayloadCryptoPort> OutboxStorePort for RocksDbWorkflowStore<C> {
    fn publisher_checkpoint(&self) -> Result<u64, OutboxError> {
        read_outbox_u64(&self.db, OUTBOX_CHECKPOINT_KEY)
    }

    fn read_after(&self, cursor: u64, limit: usize) -> Result<Vec<OutboxRecord>, OutboxError> {
        if limit == 0 {
            return Err(OutboxError::InvalidConfiguration);
        }
        let start = cursor
            .checked_add(1)
            .ok_or_else(|| OutboxError::StoreUnavailable("outbox cursor overflow".into()))?
            .to_be_bytes();
        let mut records = Vec::with_capacity(limit);
        for item in self.db.iterator_cf(
            outbox_cf(&self.db)?,
            IteratorMode::From(&start, Direction::Forward),
        ) {
            if records.len() == limit {
                break;
            }
            let (key, value) = item.map_err(outbox_unavailable)?;
            let stored_cursor = decode_outbox_cursor(key.as_ref())?;
            let entry = OutboxEntry::decode(value.as_ref())
                .map_err(|error| OutboxError::StoreUnavailable(error.to_string()))?;
            if entry.outbox_sequence != stored_cursor || entry.outbox_sequence <= cursor {
                return Err(OutboxError::StoreUnavailable(
                    "outbox key and payload sequence mismatch".into(),
                ));
            }
            records.push(load_outbox_record(&self.db, &self.crypto, entry)?);
        }
        Ok(records)
    }

    fn checkpoint(&self, expected: u64, committed: u64) -> Result<(), OutboxError> {
        let _guard = self
            .commit_lock
            .lock()
            .map_err(|error| OutboxError::StoreUnavailable(error.to_string()))?;
        let current = read_outbox_u64(&self.db, OUTBOX_CHECKPOINT_KEY)?;
        let tail = read_outbox_u64(&self.db, OUTBOX_TAIL_KEY)?;
        if current != expected {
            return Err(OutboxError::CheckpointConflict);
        }
        if committed <= expected || committed > tail {
            return Err(OutboxError::StoreUnavailable(
                "outbox checkpoint is outside the committed range".into(),
            ));
        }
        let mut options = WriteOptions::default();
        options.set_sync(true);
        self.db
            .put_cf_opt(
                outbox_meta_cf(&self.db)?,
                OUTBOX_CHECKPOINT_KEY,
                committed.to_be_bytes(),
                &options,
            )
            .map_err(outbox_unavailable)
    }
}

impl<C: PayloadCryptoPort> LocalTaskRuntimeStorePort for RocksDbWorkflowStore<C> {
    fn local_task_checkpoint(&self) -> Result<u64, LocalTaskRuntimeError> {
        read_meta_u64(&self.db, LOCAL_TASK_META_CF, LOCAL_TASK_CHECKPOINT_KEY)
            .map_err(|error| LocalTaskRuntimeError::Store(error.clone()))
    }

    fn checkpoint_local_task(
        &self,
        expected: u64,
        committed: u64,
    ) -> Result<(), LocalTaskRuntimeError> {
        let _guard = self
            .commit_lock
            .lock()
            .map_err(|error| LocalTaskRuntimeError::Store(error.to_string()))?;
        let current = read_meta_u64(&self.db, LOCAL_TASK_META_CF, LOCAL_TASK_CHECKPOINT_KEY)
            .map_err(|error| LocalTaskRuntimeError::Store(error.clone()))?;
        let tail = read_outbox_u64(&self.db, OUTBOX_TAIL_KEY)
            .map_err(|error| LocalTaskRuntimeError::Store(error.to_string()))?;
        if current != expected {
            return Err(LocalTaskRuntimeError::CheckpointConflict);
        }
        if committed <= expected || committed > tail {
            return Err(LocalTaskRuntimeError::Store(
                "local task checkpoint is outside the committed outbox range".into(),
            ));
        }
        let mut options = WriteOptions::default();
        options.set_sync(true);
        self.db
            .put_cf_opt(
                cf(&self.db, LOCAL_TASK_META_CF)
                    .map_err(|error| LocalTaskRuntimeError::Store(error.to_string()))?,
                LOCAL_TASK_CHECKPOINT_KEY,
                committed.to_be_bytes(),
                &options,
            )
            .map_err(|error| LocalTaskRuntimeError::Store(error.to_string()))
    }
}

impl<C: PayloadCryptoPort> BoundaryRuntimeStorePort for RocksDbWorkflowStore<C> {
    fn projection_checkpoint(&self) -> Result<u64, BoundaryRuntimeError> {
        read_boundary_u64(&self.db, BOUNDARY_PROJECTION_CHECKPOINT_KEY)
    }

    fn apply_projection(
        &self,
        expected_checkpoint: u64,
        committed_checkpoint: u64,
        mutations: &[BoundaryProjectionMutation],
    ) -> Result<(), BoundaryRuntimeError> {
        let _guard = self.commit_lock.lock().map_err(boundary_lock_error)?;
        let current = read_boundary_u64(&self.db, BOUNDARY_PROJECTION_CHECKPOINT_KEY)?;
        if current != expected_checkpoint {
            return Err(BoundaryRuntimeError::ProjectionCheckpointConflict);
        }
        if committed_checkpoint <= expected_checkpoint {
            return Err(BoundaryRuntimeError::NonContiguousProjection);
        }
        let mut batch = WriteBatch::default();
        for mutation in mutations {
            apply_boundary_projection_mutation(&self.db, &mut batch, mutation)?;
        }
        batch.put_cf(
            boundary_meta_cf(&self.db)?,
            BOUNDARY_PROJECTION_CHECKPOINT_KEY,
            committed_checkpoint.to_be_bytes(),
        );
        write_boundary_batch(&self.db, batch)
    }

    fn claim_due_timers(
        &self,
        now_epoch_ms: u64,
        lease_until_epoch_ms: u64,
        worker_id: &str,
        limit: usize,
    ) -> Result<Vec<ClaimedTimer>, BoundaryRuntimeError> {
        let _guard = self.commit_lock.lock().map_err(boundary_lock_error)?;
        let mut batch = WriteBatch::default();
        let mut claims = Vec::with_capacity(limit);
        for item in self
            .db
            .iterator_cf(boundary_timer_index_cf(&self.db)?, IteratorMode::Start)
        {
            if claims.len() == limit {
                break;
            }
            let (index_key, _) = item.map_err(boundary_unavailable)?;
            let (available_at, subscription_key) = split_due_index_key(index_key.as_ref())?;
            if available_at > now_epoch_ms {
                break;
            }
            let Some(bytes) = self
                .db
                .get_cf(boundary_subscriptions_cf(&self.db)?, subscription_key)
                .map_err(boundary_unavailable)?
            else {
                return Err(BoundaryRuntimeError::Store(
                    "timer index references a missing subscription".into(),
                ));
            };
            let mut record = decode_boundary_subscription(&bytes)?;
            if record.timer_schedule.is_none() || record.available_at_epoch_ms != available_at {
                return Err(BoundaryRuntimeError::Store(
                    "timer index and subscription disagree".into(),
                ));
            }
            if record.dead_lettered || record.lease_until_epoch_ms > now_epoch_ms {
                continue;
            }
            record.attempts = record.attempts.saturating_add(1);
            record.lease_version = record.lease_version.saturating_add(1);
            record.lease_until_epoch_ms = lease_until_epoch_ms;
            worker_id.clone_into(&mut record.worker_id);
            let subscription = subscription_from_record(&record)?;
            claims.push(ClaimedTimer {
                subscription,
                generation: record.generation,
                attempts: record.attempts,
                lease_version: record.lease_version,
            });
            batch.put_cf(
                boundary_subscriptions_cf(&self.db)?,
                subscription_key,
                record.encode_to_vec(),
            );
        }
        if !claims.is_empty() {
            write_boundary_batch(&self.db, batch)?;
        }
        Ok(claims)
    }

    fn complete_timer(
        &self,
        claim: &ClaimedTimer,
        completion: TimerDispatchCompletion,
    ) -> Result<(), BoundaryRuntimeError> {
        let _guard = self.commit_lock.lock().map_err(boundary_lock_error)?;
        let key = boundary_subscription_storage_key(&claim.subscription.key);
        let mut record = load_boundary_subscription_record(&self.db, &key)?;
        validate_boundary_timer_claim(&record, claim)?;
        let old_index = boundary_due_index_key(record.available_at_epoch_ms, &key);
        let mut batch = WriteBatch::default();
        batch.delete_cf(boundary_timer_index_cf(&self.db)?, old_index);
        if let Some(schedule) = completion.next_schedule {
            set_record_schedule(&mut record, Some(schedule));
            record.generation = record.generation.saturating_add(1);
            record.attempts = 0;
            record.available_at_epoch_ms = schedule.due_at_epoch_ms;
            record.lease_until_epoch_ms = 0;
            record.worker_id.clear();
            batch.put_cf(
                boundary_timer_index_cf(&self.db)?,
                boundary_due_index_key(schedule.due_at_epoch_ms, &key),
                [],
            );
        } else {
            set_record_schedule(&mut record, None);
            record.lease_until_epoch_ms = 0;
            record.worker_id.clear();
        }
        batch.put_cf(
            boundary_subscriptions_cf(&self.db)?,
            key,
            record.encode_to_vec(),
        );
        write_boundary_batch(&self.db, batch)
    }

    fn fail_timer(
        &self,
        claim: &ClaimedTimer,
        retry_at_epoch_ms: u64,
        dead_letter: bool,
    ) -> Result<(), BoundaryRuntimeError> {
        let _guard = self.commit_lock.lock().map_err(boundary_lock_error)?;
        let key = boundary_subscription_storage_key(&claim.subscription.key);
        let mut record = load_boundary_subscription_record(&self.db, &key)?;
        validate_boundary_timer_claim(&record, claim)?;
        let mut batch = WriteBatch::default();
        batch.delete_cf(
            boundary_timer_index_cf(&self.db)?,
            boundary_due_index_key(record.available_at_epoch_ms, &key),
        );
        record.available_at_epoch_ms = retry_at_epoch_ms;
        record.lease_until_epoch_ms = 0;
        record.worker_id.clear();
        record.dead_lettered = dead_letter;
        if !dead_letter {
            batch.put_cf(
                boundary_timer_index_cf(&self.db)?,
                boundary_due_index_key(retry_at_epoch_ms, &key),
                [],
            );
        }
        batch.put_cf(
            boundary_subscriptions_cf(&self.db)?,
            key,
            record.encode_to_vec(),
        );
        write_boundary_batch(&self.db, batch)
    }

    fn enqueue_signal(
        &self,
        signal: &BoundarySignal,
    ) -> Result<SignalEnqueueOutcome, BoundaryRuntimeError> {
        let _guard = self.commit_lock.lock().map_err(boundary_lock_error)?;
        let key = boundary_signal_storage_key(&signal.tenant_id, &signal.signal_id);
        if let Some(bytes) = self
            .db
            .get_cf(boundary_signals_cf(&self.db)?, &key)
            .map_err(boundary_unavailable)?
        {
            let existing = decode_boundary_signal(&bytes)?;
            return if signal_from_record(&existing)? == *signal {
                Ok(SignalEnqueueOutcome::Duplicate)
            } else {
                Err(BoundaryRuntimeError::SignalConflict)
            };
        }
        let record = signal_to_record(signal);
        let mut batch = WriteBatch::default();
        batch.put_cf(boundary_signals_cf(&self.db)?, &key, record.encode_to_vec());
        batch.put_cf(
            boundary_signal_index_cf(&self.db)?,
            boundary_due_index_key(record.available_at_epoch_ms, &key),
            [],
        );
        write_boundary_batch(&self.db, batch)?;
        Ok(SignalEnqueueOutcome::Enqueued)
    }

    fn claim_correlations(
        &self,
        now_epoch_ms: u64,
        lease_until_epoch_ms: u64,
        worker_id: &str,
        limit: usize,
        max_subscriptions_per_instance: usize,
    ) -> Result<Vec<ClaimedCorrelation>, BoundaryRuntimeError> {
        let _guard = self.commit_lock.lock().map_err(boundary_lock_error)?;
        let mut batch = WriteBatch::default();
        let mut claims = Vec::with_capacity(limit);
        for item in self
            .db
            .iterator_cf(boundary_signal_index_cf(&self.db)?, IteratorMode::Start)
        {
            if claims.len() == limit {
                break;
            }
            let (index_key, _) = item.map_err(boundary_unavailable)?;
            let (available_at, signal_key) = split_due_index_key(index_key.as_ref())?;
            if available_at > now_epoch_ms {
                break;
            }
            let Some(bytes) = self
                .db
                .get_cf(boundary_signals_cf(&self.db)?, signal_key)
                .map_err(boundary_unavailable)?
            else {
                return Err(BoundaryRuntimeError::Store(
                    "signal index references a missing record".into(),
                ));
            };
            let mut record = decode_boundary_signal(&bytes)?;
            if record.available_at_epoch_ms != available_at {
                return Err(BoundaryRuntimeError::Store(
                    "signal index and record disagree".into(),
                ));
            }
            if record.completed
                || record.dead_lettered
                || record.lease_until_epoch_ms > now_epoch_ms
            {
                continue;
            }
            let signal = signal_from_record(&record)?;
            let subscription =
                correlate_boundary_subscription(&self.db, &signal, max_subscriptions_per_instance)?;
            record.attempts = record.attempts.saturating_add(1);
            record.lease_version = record.lease_version.saturating_add(1);
            record.lease_until_epoch_ms = lease_until_epoch_ms;
            worker_id.clone_into(&mut record.worker_id);
            claims.push(ClaimedCorrelation {
                signal,
                subscription,
                attempts: record.attempts,
                lease_version: record.lease_version,
            });
            batch.put_cf(
                boundary_signals_cf(&self.db)?,
                signal_key,
                record.encode_to_vec(),
            );
        }
        if !claims.is_empty() {
            write_boundary_batch(&self.db, batch)?;
        }
        Ok(claims)
    }

    fn complete_correlation(&self, claim: &ClaimedCorrelation) -> Result<(), BoundaryRuntimeError> {
        let _guard = self.commit_lock.lock().map_err(boundary_lock_error)?;
        update_boundary_signal_claim(&self.db, claim, 0, false, true)
    }

    fn fail_correlation(
        &self,
        claim: &ClaimedCorrelation,
        retry_at_epoch_ms: u64,
        dead_letter: bool,
    ) -> Result<(), BoundaryRuntimeError> {
        let _guard = self.commit_lock.lock().map_err(boundary_lock_error)?;
        update_boundary_signal_claim(&self.db, claim, retry_at_epoch_ms, dead_letter, false)
    }

    fn reschedule_timer(
        &self,
        key: &BoundarySubscriptionKey,
        new_due_at_epoch_ms: u64,
    ) -> Result<u64, BoundaryRuntimeError> {
        let _guard = self.commit_lock.lock().map_err(boundary_lock_error)?;
        let storage_key = boundary_subscription_storage_key(key);
        let current_bytes = self
            .db
            .get_cf(boundary_subscriptions_cf(&self.db)?, &storage_key)
            .map_err(boundary_unavailable)?
            .ok_or(BoundaryRuntimeError::TimerNotFound)?;
        let mut record = decode_boundary_subscription(&current_bytes)?;
        let Some(schedule) = record.timer_schedule.as_mut() else {
            return Err(BoundaryRuntimeError::TimerNotFound);
        };
        let previous = record.available_at_epoch_ms;
        let mut batch = WriteBatch::default();
        batch.delete_cf(
            boundary_timer_index_cf(&self.db)?,
            boundary_due_index_key(previous, &storage_key),
        );
        schedule.due_at_epoch_ms = new_due_at_epoch_ms;
        record.available_at_epoch_ms = new_due_at_epoch_ms;
        record.lease_until_epoch_ms = 0;
        record.worker_id.clear();
        record.dead_lettered = false;
        batch.put_cf(
            boundary_subscriptions_cf(&self.db)?,
            &storage_key,
            record.encode_to_vec(),
        );
        batch.put_cf(
            boundary_timer_index_cf(&self.db)?,
            boundary_due_index_key(new_due_at_epoch_ms, &storage_key),
            [],
        );
        write_boundary_batch(&self.db, batch)?;
        Ok(previous)
    }

    fn list_active_timers(
        &self,
        tenant_id: &TenantId,
        instance_id: Option<&InstanceId>,
        limit: usize,
    ) -> Result<Vec<ActiveTimerInfo>, BoundaryRuntimeError> {
        self.list_active_boundary_timers(tenant_id, instance_id, limit)
    }

    fn broadcast_signal(
        &self,
        tenant_id: &TenantId,
        signal_id: &str,
        signal_ref: &str,
        exclude_instance_id: Option<&InstanceId>,
        occurred_at_epoch_ms: u64,
        authorization_context_ref: &str,
        max_targets: usize,
    ) -> Result<(u32, u32), BoundaryRuntimeError> {
        let _guard = self.commit_lock.lock().map_err(boundary_lock_error)?;
        let (batch_opt, matched, enqueued) = self.prepare_boundary_broadcast_signal_batch(
            tenant_id,
            signal_id,
            signal_ref,
            exclude_instance_id,
            occurred_at_epoch_ms,
            authorization_context_ref,
            max_targets,
        )?;
        if let Some(prepared) = batch_opt {
            let mut batch = WriteBatch::default();
            for mutation in &prepared.mutations {
                if let Some(cf) = self.db.cf_handle(&mutation.column_family) {
                    match &mutation.value {
                        Some(val) => batch.put_cf(cf, &mutation.key, val),
                        None => batch.delete_cf(cf, &mutation.key),
                    }
                }
            }
            write_boundary_batch(&self.db, batch)?;
        }
        Ok((matched, enqueued))
    }
}

fn apply_boundary_projection_mutation(
    db: &DB,
    batch: &mut WriteBatch,
    mutation: &BoundaryProjectionMutation,
) -> Result<(), BoundaryRuntimeError> {
    match mutation {
        BoundaryProjectionMutation::Upsert(subscription) => {
            let key = boundary_subscription_storage_key(&subscription.key);
            if let Some(bytes) = db
                .get_cf(boundary_subscriptions_cf(db)?, &key)
                .map_err(boundary_unavailable)?
            {
                let existing = decode_boundary_subscription(&bytes)?;
                if existing.timer_schedule.is_some() {
                    batch.delete_cf(
                        boundary_timer_index_cf(db)?,
                        boundary_due_index_key(existing.available_at_epoch_ms, &key),
                    );
                }
            }
            let record = subscription_to_record(subscription);
            if record.timer_schedule.is_some() {
                batch.put_cf(
                    boundary_timer_index_cf(db)?,
                    boundary_due_index_key(record.available_at_epoch_ms, &key),
                    [],
                );
            }
            batch.put_cf(boundary_subscriptions_cf(db)?, key, record.encode_to_vec());
        }
        BoundaryProjectionMutation::DisarmBoundary(key) => {
            delete_boundary_subscription(db, batch, key)?;
        }
        BoundaryProjectionMutation::DisarmAttached {
            tenant_id,
            instance_id,
            attached_node_id,
        } => {
            for (key, record) in scan_boundary_subscriptions(db, tenant_id, instance_id)? {
                if record.attached_node_id == attached_node_id.as_str() {
                    delete_boundary_subscription_record(db, batch, &key, &record)?;
                }
            }
        }
        BoundaryProjectionMutation::RemoveInstance {
            tenant_id,
            instance_id,
        } => {
            for (key, record) in scan_boundary_subscriptions(db, tenant_id, instance_id)? {
                delete_boundary_subscription_record(db, batch, &key, &record)?;
            }
        }
    }
    Ok(())
}

fn delete_boundary_subscription(
    db: &DB,
    batch: &mut WriteBatch,
    key: &BoundarySubscriptionKey,
) -> Result<(), BoundaryRuntimeError> {
    let storage_key = boundary_subscription_storage_key(key);
    let Some(bytes) = db
        .get_cf(boundary_subscriptions_cf(db)?, &storage_key)
        .map_err(boundary_unavailable)?
    else {
        return Ok(());
    };
    let record = decode_boundary_subscription(&bytes)?;
    delete_boundary_subscription_record(db, batch, &storage_key, &record)
}

fn delete_boundary_subscription_record(
    db: &DB,
    batch: &mut WriteBatch,
    storage_key: &[u8],
    record: &BoundarySubscriptionRecord,
) -> Result<(), BoundaryRuntimeError> {
    if record.timer_schedule.is_some() {
        batch.delete_cf(
            boundary_timer_index_cf(db)?,
            boundary_due_index_key(record.available_at_epoch_ms, storage_key),
        );
    }
    batch.delete_cf(boundary_subscriptions_cf(db)?, storage_key);
    Ok(())
}

fn scan_boundary_subscriptions(
    db: &DB,
    tenant_id: &TenantId,
    instance_id: &InstanceId,
) -> Result<Vec<(Vec<u8>, BoundarySubscriptionRecord)>, BoundaryRuntimeError> {
    let prefix = boundary_subscription_prefix(tenant_id, instance_id);
    let mut records = Vec::new();
    for item in db.iterator_cf(
        boundary_subscriptions_cf(db)?,
        IteratorMode::From(&prefix, Direction::Forward),
    ) {
        let (key, value) = item.map_err(boundary_unavailable)?;
        if !key.starts_with(&prefix) {
            break;
        }
        records.push((key.to_vec(), decode_boundary_subscription(value.as_ref())?));
    }
    Ok(records)
}

fn correlate_boundary_subscription(
    db: &DB,
    signal: &BoundarySignal,
    max_subscriptions_per_instance: usize,
) -> Result<Option<ProjectedBoundarySubscription>, BoundaryRuntimeError> {
    let records = scan_boundary_subscriptions(db, &signal.tenant_id, &signal.instance_id)?;
    if records.len() > max_subscriptions_per_instance {
        return Err(BoundaryRuntimeError::CorrelationScanLimitExceeded);
    }
    let mut matched = None;
    for (_, record) in records {
        let subscription = subscription_from_record(&record)?;
        if rocks_trigger_matches_signal(&subscription.trigger, signal) {
            if matched.is_some() {
                return Err(BoundaryRuntimeError::AmbiguousCorrelation);
            }
            matched = Some(subscription);
        }
    }
    Ok(matched)
}

fn rocks_trigger_matches_signal(trigger: &BoundaryTrigger, signal: &BoundarySignal) -> bool {
    match (trigger, signal.kind) {
        (BoundaryTrigger::Message { message_ref }, BoundarySignalKind::Message) => {
            signal.reference.as_ref() == Some(message_ref)
        }
        (BoundaryTrigger::Error { error_ref }, BoundarySignalKind::Error) => {
            error_ref.is_none() || error_ref.as_ref() == signal.reference.as_ref()
        }
        (BoundaryTrigger::Signal { signal_ref }, BoundarySignalKind::Signal) => {
            signal.reference.as_ref() == Some(signal_ref)
        }
        _ => false,
    }
}

fn update_boundary_signal_claim(
    db: &DB,
    claim: &ClaimedCorrelation,
    retry_at_epoch_ms: u64,
    dead_letter: bool,
    completed: bool,
) -> Result<(), BoundaryRuntimeError> {
    let key = boundary_signal_storage_key(&claim.signal.tenant_id, &claim.signal.signal_id);
    let mut record = load_boundary_signal_record(db, &key)?;
    if record.lease_version != claim.lease_version || record.worker_id.is_empty() {
        return Err(BoundaryRuntimeError::LeaseConflict);
    }
    let mut batch = WriteBatch::default();
    batch.delete_cf(
        boundary_signal_index_cf(db)?,
        boundary_due_index_key(record.available_at_epoch_ms, &key),
    );
    record.available_at_epoch_ms = retry_at_epoch_ms;
    record.lease_until_epoch_ms = 0;
    record.worker_id.clear();
    record.dead_lettered = dead_letter;
    record.completed = completed;
    if !dead_letter && !completed {
        batch.put_cf(
            boundary_signal_index_cf(db)?,
            boundary_due_index_key(retry_at_epoch_ms, &key),
            [],
        );
    }
    batch.put_cf(boundary_signals_cf(db)?, key, record.encode_to_vec());
    write_boundary_batch(db, batch)
}

fn validate_boundary_timer_claim(
    record: &BoundarySubscriptionRecord,
    claim: &ClaimedTimer,
) -> Result<(), BoundaryRuntimeError> {
    if record.lease_version != claim.lease_version
        || record.generation != claim.generation
        || record.worker_id.is_empty()
    {
        Err(BoundaryRuntimeError::LeaseConflict)
    } else {
        Ok(())
    }
}

fn subscription_to_record(
    subscription: &ProjectedBoundarySubscription,
) -> BoundarySubscriptionRecord {
    let (trigger_kind, trigger_reference) = boundary_trigger_to_storage(&subscription.trigger);
    let mut record = BoundarySubscriptionRecord {
        storage_schema_version: STORAGE_SCHEMA_VERSION,
        tenant_id: subscription.key.tenant_id.to_string(),
        instance_id: subscription.key.instance_id.to_string(),
        boundary_event_id: subscription.key.boundary_event_id.to_string(),
        attached_node_id: subscription.attached_node_id.to_string(),
        target_node_id: subscription.target_node_id.to_string(),
        cancel_activity: subscription.cancel_activity,
        trigger_kind,
        trigger_reference,
        armed_at_epoch_ms: subscription.armed_at_epoch_ms,
        armed_event_id: subscription.armed_event_id.clone(),
        timer_schedule: None,
        generation: 0,
        attempts: 0,
        available_at_epoch_ms: 0,
        lease_until_epoch_ms: 0,
        lease_version: 0,
        worker_id: String::new(),
        dead_lettered: false,
        workflow_type: subscription.workflow_type.to_string(),
        workflow_version: subscription.workflow_version.to_string(),
    };
    set_record_schedule(&mut record, subscription.timer_schedule);
    if let Some(schedule) = subscription.timer_schedule {
        record.available_at_epoch_ms = schedule.due_at_epoch_ms;
    }
    record
}

fn subscription_from_record(
    record: &BoundarySubscriptionRecord,
) -> Result<ProjectedBoundarySubscription, BoundaryRuntimeError> {
    validate_boundary_storage_schema(record.storage_schema_version)?;
    Ok(ProjectedBoundarySubscription {
        key: BoundarySubscriptionKey {
            tenant_id: TenantId::new(record.tenant_id.clone())
                .map_err(boundary_identifier_error)?,
            instance_id: InstanceId::new(record.instance_id.clone())
                .map_err(boundary_identifier_error)?,
            boundary_event_id: NodeId::new(record.boundary_event_id.clone())
                .map_err(boundary_identifier_error)?,
        },
        attached_node_id: NodeId::new(record.attached_node_id.clone())
            .map_err(boundary_identifier_error)?,
        target_node_id: NodeId::new(record.target_node_id.clone())
            .map_err(boundary_identifier_error)?,
        cancel_activity: record.cancel_activity,
        trigger: boundary_trigger_from_storage(record.trigger_kind, &record.trigger_reference)?,
        armed_at_epoch_ms: record.armed_at_epoch_ms,
        armed_event_id: non_empty_boundary(&record.armed_event_id, "armed_event_id")?.to_owned(),
        timer_schedule: record_schedule(record)?,
        workflow_type: WorkflowType::new(record.workflow_type.clone())
            .map_err(boundary_identifier_error)?,
        workflow_version: WorkflowVersion::new(record.workflow_version.clone())
            .map_err(boundary_identifier_error)?,
    })
}

fn set_record_schedule(record: &mut BoundarySubscriptionRecord, schedule: Option<TimerSchedule>) {
    record.timer_schedule = schedule.map(|schedule| BoundaryTimerScheduleRecord {
        due_at_epoch_ms: schedule.due_at_epoch_ms,
        interval_ms: schedule.interval_ms,
        remaining_firings: schedule.remaining_firings,
    });
}

fn record_schedule(
    record: &BoundarySubscriptionRecord,
) -> Result<Option<TimerSchedule>, BoundaryRuntimeError> {
    let Some(schedule) = &record.timer_schedule else {
        return Ok(None);
    };
    if schedule.due_at_epoch_ms == 0
        || schedule.interval_ms == Some(0)
        || schedule.remaining_firings == Some(0)
    {
        return Err(BoundaryRuntimeError::Store(
            "invalid persisted timer schedule".into(),
        ));
    }
    Ok(Some(TimerSchedule {
        due_at_epoch_ms: schedule.due_at_epoch_ms,
        interval_ms: schedule.interval_ms,
        remaining_firings: schedule.remaining_firings,
    }))
}

fn signal_to_record(signal: &BoundarySignal) -> BoundarySignalRecord {
    BoundarySignalRecord {
        storage_schema_version: STORAGE_SCHEMA_VERSION,
        signal_id: signal.signal_id.clone(),
        tenant_id: signal.tenant_id.to_string(),
        instance_id: signal.instance_id.to_string(),
        signal_kind: match signal.kind {
            BoundarySignalKind::Message => 1,
            BoundarySignalKind::Error => 2,
            BoundarySignalKind::Signal => 3,
        },
        reference: signal.reference.clone(),
        occurred_at_epoch_ms: signal.occurred_at_epoch_ms,
        authorization_context_ref: signal.authorization_context_ref.clone(),
        attempts: 0,
        available_at_epoch_ms: signal.occurred_at_epoch_ms,
        lease_until_epoch_ms: 0,
        lease_version: 0,
        worker_id: String::new(),
        completed: false,
        dead_lettered: false,
    }
}

fn signal_from_record(
    record: &BoundarySignalRecord,
) -> Result<BoundarySignal, BoundaryRuntimeError> {
    validate_boundary_storage_schema(record.storage_schema_version)?;
    let kind = match record.signal_kind {
        1 => BoundarySignalKind::Message,
        2 => BoundarySignalKind::Error,
        3 => BoundarySignalKind::Signal,
        _ => {
            return Err(BoundaryRuntimeError::Store(
                "invalid persisted boundary signal kind".into(),
            ));
        }
    };
    Ok(BoundarySignal {
        signal_id: non_empty_boundary(&record.signal_id, "signal_id")?.to_owned(),
        tenant_id: TenantId::new(record.tenant_id.clone()).map_err(boundary_identifier_error)?,
        instance_id: InstanceId::new(record.instance_id.clone())
            .map_err(boundary_identifier_error)?,
        kind,
        reference: record.reference.clone(),
        occurred_at_epoch_ms: record.occurred_at_epoch_ms,
        authorization_context_ref: non_empty_boundary(
            &record.authorization_context_ref,
            "authorization_context_ref",
        )?
        .to_owned(),
    })
}

fn boundary_trigger_to_storage(trigger: &BoundaryTrigger) -> (i32, String) {
    match trigger {
        BoundaryTrigger::Timer { kind, expression } => (
            match kind {
                BoundaryTimerKind::Date => 1,
                BoundaryTimerKind::Duration => 2,
                BoundaryTimerKind::Cycle => 3,
            },
            expression.clone(),
        ),
        BoundaryTrigger::Error { error_ref } => (4, error_ref.clone().unwrap_or_default()),
        BoundaryTrigger::Message { message_ref } => (5, message_ref.clone()),
        BoundaryTrigger::Signal { signal_ref } => (6, signal_ref.clone()),
        BoundaryTrigger::Escalation { escalation_ref } => {
            (7, escalation_ref.clone().unwrap_or_default())
        }
        BoundaryTrigger::Conditional { expression } => (8, expression.clone()),
    }
}

fn boundary_trigger_from_storage(
    kind: i32,
    reference: &str,
) -> Result<BoundaryTrigger, BoundaryRuntimeError> {
    match kind {
        1 => Ok(BoundaryTrigger::Timer {
            kind: BoundaryTimerKind::Date,
            expression: non_empty_boundary(reference, "timer_expression")?.to_owned(),
        }),
        2 => Ok(BoundaryTrigger::Timer {
            kind: BoundaryTimerKind::Duration,
            expression: non_empty_boundary(reference, "timer_expression")?.to_owned(),
        }),
        3 => Ok(BoundaryTrigger::Timer {
            kind: BoundaryTimerKind::Cycle,
            expression: non_empty_boundary(reference, "timer_expression")?.to_owned(),
        }),
        4 => Ok(BoundaryTrigger::Error {
            error_ref: (!reference.is_empty()).then(|| reference.to_owned()),
        }),
        5 => Ok(BoundaryTrigger::Message {
            message_ref: non_empty_boundary(reference, "message_ref")?.to_owned(),
        }),
        6 => Ok(BoundaryTrigger::Signal {
            signal_ref: non_empty_boundary(reference, "signal_ref")?.to_owned(),
        }),
        7 => Ok(BoundaryTrigger::Escalation {
            escalation_ref: (!reference.is_empty()).then(|| reference.to_owned()),
        }),
        8 => Ok(BoundaryTrigger::Conditional {
            expression: non_empty_boundary(reference, "conditional_expression")?.to_owned(),
        }),
        _ => Err(BoundaryRuntimeError::Store(
            "invalid persisted boundary trigger kind".into(),
        )),
    }
}

fn load_boundary_subscription_record(
    db: &DB,
    key: &[u8],
) -> Result<BoundarySubscriptionRecord, BoundaryRuntimeError> {
    let bytes = db
        .get_cf(boundary_subscriptions_cf(db)?, key)
        .map_err(boundary_unavailable)?
        .ok_or(BoundaryRuntimeError::LeaseConflict)?;
    decode_boundary_subscription(&bytes)
}

fn load_boundary_signal_record(
    db: &DB,
    key: &[u8],
) -> Result<BoundarySignalRecord, BoundaryRuntimeError> {
    let bytes = db
        .get_cf(boundary_signals_cf(db)?, key)
        .map_err(boundary_unavailable)?
        .ok_or(BoundaryRuntimeError::LeaseConflict)?;
    decode_boundary_signal(&bytes)
}

fn decode_boundary_subscription(
    bytes: &[u8],
) -> Result<BoundarySubscriptionRecord, BoundaryRuntimeError> {
    let record = BoundarySubscriptionRecord::decode(bytes)
        .map_err(|error| BoundaryRuntimeError::Store(error.to_string()))?;
    validate_boundary_storage_schema(record.storage_schema_version)?;
    Ok(record)
}

fn decode_boundary_signal(bytes: &[u8]) -> Result<BoundarySignalRecord, BoundaryRuntimeError> {
    let record = BoundarySignalRecord::decode(bytes)
        .map_err(|error| BoundaryRuntimeError::Store(error.to_string()))?;
    validate_boundary_storage_schema(record.storage_schema_version)?;
    Ok(record)
}

fn validate_boundary_storage_schema(version: u32) -> Result<(), BoundaryRuntimeError> {
    if version == STORAGE_SCHEMA_VERSION {
        Ok(())
    } else {
        Err(BoundaryRuntimeError::Store(format!(
            "unsupported boundary storage schema {version}"
        )))
    }
}

fn read_boundary_u64(db: &DB, key: &[u8]) -> Result<u64, BoundaryRuntimeError> {
    let value = db
        .get_cf(boundary_meta_cf(db)?, key)
        .map_err(boundary_unavailable)?;
    decode_u64_value(value.as_deref()).map_err(BoundaryRuntimeError::Store)
}

fn write_boundary_batch(db: &DB, batch: WriteBatch) -> Result<(), BoundaryRuntimeError> {
    let mut options = WriteOptions::default();
    options.set_sync(true);
    db.write_opt(batch, &options).map_err(boundary_unavailable)
}

fn split_due_index_key(key: &[u8]) -> Result<(u64, &[u8]), BoundaryRuntimeError> {
    let (due, suffix) = key
        .split_at_checked(8)
        .ok_or_else(|| BoundaryRuntimeError::Store("invalid boundary due-index key".into()))?;
    let due: [u8; 8] = due
        .try_into()
        .map_err(|_| BoundaryRuntimeError::Store("invalid boundary due-index key".into()))?;
    if suffix.is_empty() {
        return Err(BoundaryRuntimeError::Store(
            "empty boundary due-index suffix".into(),
        ));
    }
    Ok((u64::from_be_bytes(due), suffix))
}

fn boundary_due_index_key(available_at_epoch_ms: u64, storage_key: &[u8]) -> Vec<u8> {
    let mut key = available_at_epoch_ms.to_be_bytes().to_vec();
    key.extend_from_slice(storage_key);
    key
}

fn boundary_subscription_prefix(tenant: &TenantId, instance: &InstanceId) -> Vec<u8> {
    let mut key = Vec::new();
    push_component(&mut key, tenant.as_str());
    push_component(&mut key, instance.as_str());
    key
}

fn boundary_subscription_storage_key(key: &BoundarySubscriptionKey) -> Vec<u8> {
    let mut storage_key = boundary_subscription_prefix(&key.tenant_id, &key.instance_id);
    push_component(&mut storage_key, key.boundary_event_id.as_str());
    storage_key
}

fn boundary_signal_storage_key(tenant: &TenantId, signal_id: &str) -> Vec<u8> {
    let mut key = Vec::new();
    push_component(&mut key, tenant.as_str());
    push_component(&mut key, signal_id);
    key
}

fn non_empty_boundary<'a>(value: &'a str, field: &str) -> Result<&'a str, BoundaryRuntimeError> {
    if value.trim().is_empty() {
        Err(BoundaryRuntimeError::Store(format!(
            "persisted boundary field {field} is empty"
        )))
    } else {
        Ok(value)
    }
}

fn boundary_identifier_error(error: impl std::fmt::Display) -> BoundaryRuntimeError {
    BoundaryRuntimeError::Store(error.to_string())
}

fn boundary_lock_error(error: impl std::fmt::Display) -> BoundaryRuntimeError {
    BoundaryRuntimeError::Store(error.to_string())
}

#[allow(clippy::needless_pass_by_value)]
fn boundary_unavailable(error: rocksdb::Error) -> BoundaryRuntimeError {
    BoundaryRuntimeError::Store(error.to_string())
}

fn boundary_subscriptions_cf(db: &DB) -> Result<&rocksdb::ColumnFamily, BoundaryRuntimeError> {
    boundary_named_cf(db, BOUNDARY_SUBSCRIPTIONS_CF)
}

fn boundary_timer_index_cf(db: &DB) -> Result<&rocksdb::ColumnFamily, BoundaryRuntimeError> {
    boundary_named_cf(db, BOUNDARY_TIMER_INDEX_CF)
}

fn boundary_signals_cf(db: &DB) -> Result<&rocksdb::ColumnFamily, BoundaryRuntimeError> {
    boundary_named_cf(db, BOUNDARY_SIGNALS_CF)
}

fn boundary_signal_index_cf(db: &DB) -> Result<&rocksdb::ColumnFamily, BoundaryRuntimeError> {
    boundary_named_cf(db, BOUNDARY_SIGNAL_INDEX_CF)
}

fn boundary_meta_cf(db: &DB) -> Result<&rocksdb::ColumnFamily, BoundaryRuntimeError> {
    boundary_named_cf(db, BOUNDARY_META_CF)
}

fn boundary_named_cf<'a>(
    db: &'a DB,
    name: &str,
) -> Result<&'a rocksdb::ColumnFamily, BoundaryRuntimeError> {
    db.cf_handle(name)
        .ok_or_else(|| BoundaryRuntimeError::Store(format!("missing RocksDB column family {name}")))
}

fn build_commit_batch(
    db: &DB,
    request: &CommitRequest,
    prepared_events: Vec<(EventEnvelope, EncryptedEventRecord, Vec<u8>)>,
    prepared_snapshot: Option<(Vec<u8>, EncryptedSnapshotRecord)>,
    prepared_audit: (Vec<u8>, EncryptedAuthorizationAuditRecord),
    outbox_tail: u64,
) -> Result<WriteBatch, StoreError> {
    if db
        .get_cf(cf(db, AUTHORIZATION_AUDIT_CF)?, &prepared_audit.0)
        .map_err(unavailable)?
        .is_some()
    {
        return Err(StoreError::InvalidAuthorizationAudit);
    }
    let mut batch = WriteBatch::default();
    let mut outbox_sequence = outbox_tail;
    for (event, record, event_key) in prepared_events {
        let dedup_key = dedup_storage_key(&request.tenant_id, &event.metadata.event_id);
        if db
            .get_cf(cf(db, DEDUP_CF)?, &dedup_key)
            .map_err(unavailable)?
            .is_some()
        {
            return Err(StoreError::DuplicateEvent);
        }
        batch.put_cf(cf(db, EVENTS_CF)?, &event_key, record.encode_to_vec());
        batch.put_cf(cf(db, DEDUP_CF)?, dedup_key, []);
        outbox_sequence = outbox_sequence
            .checked_add(1)
            .ok_or_else(|| StoreError::Unavailable("outbox sequence overflow".into()))?;
        batch.put_cf(
            cf(db, OUTBOX_CF)?,
            outbox_sequence.to_be_bytes(),
            OutboxEntry {
                tenant_id: request.tenant_id.to_string(),
                instance_id: request.instance_id.to_string(),
                sequence: event.metadata.sequence,
                event_id: event.metadata.event_id,
                outbox_sequence,
            }
            .encode_to_vec(),
        );
    }
    batch.put_cf(
        cf(db, OUTBOX_META_CF)?,
        OUTBOX_TAIL_KEY,
        outbox_sequence.to_be_bytes(),
    );
    if let Some((snapshot_key, snapshot)) = prepared_snapshot {
        batch.put_cf(
            cf(db, SNAPSHOTS_CF)?,
            snapshot_key,
            snapshot.encode_to_vec(),
        );
    }
    batch.put_cf(
        cf(db, STREAM_META_CF)?,
        stream_meta_key(&request.tenant_id, &request.instance_id),
        request.result.version.to_be_bytes(),
    );
    batch.put_cf(
        cf(db, IDEMPOTENCY_CF)?,
        idempotency_storage_key(
            &request.tenant_id,
            &request.actor_id,
            &request.idempotency_key,
        ),
        command_result(request).encode_to_vec(),
    );
    batch.put_cf(
        cf(db, AUTHORIZATION_AUDIT_CF)?,
        prepared_audit.0,
        prepared_audit.1.encode_to_vec(),
    );
    Ok(batch)
}

fn build_prepared_workflow_batch(
    db: &DB,
    request: &CommitRequest,
    prepared_events: Vec<(EventEnvelope, EncryptedEventRecord, Vec<u8>)>,
    prepared_snapshot: Option<(Vec<u8>, EncryptedSnapshotRecord)>,
    prepared_audit: (Vec<u8>, EncryptedAuthorizationAuditRecord),
) -> Result<PreparedAtomicBatch, StoreError> {
    let idempotency_key = idempotency_storage_key(
        &request.tenant_id,
        &request.actor_id,
        &request.idempotency_key,
    );
    let stream_key = stream_meta_key(&request.tenant_id, &request.instance_id);
    let mut preconditions =
        Vec::with_capacity(prepared_events.len().saturating_mul(2).saturating_add(4));
    let mut mutations =
        Vec::with_capacity(prepared_events.len().saturating_mul(2).saturating_add(4));
    let mut outbox_appends = Vec::with_capacity(prepared_events.len());
    add_current_value_precondition(
        &mut preconditions,
        STREAM_META_CF,
        stream_key.clone(),
        Some(request.expected_version.to_be_bytes().as_slice())
            .filter(|_| request.expected_version > 0),
    );
    add_missing_precondition(&mut preconditions, IDEMPOTENCY_CF, idempotency_key.clone());
    add_missing_precondition(
        &mut preconditions,
        AUTHORIZATION_AUDIT_CF,
        prepared_audit.0.clone(),
    );
    if let Some((snapshot_key, _)) = &prepared_snapshot {
        add_current_db_precondition(db, &mut preconditions, SNAPSHOTS_CF, snapshot_key.clone())?;
    }

    let mut event_ids = BTreeSet::new();
    for (event, record, event_key) in prepared_events {
        if !event_ids.insert(event.metadata.event_id.clone()) {
            return Err(StoreError::DuplicateEvent);
        }
        add_missing_precondition(&mut preconditions, EVENTS_CF, event_key.clone());
        let dedup_key = dedup_storage_key(&request.tenant_id, &event.metadata.event_id);
        add_missing_precondition(&mut preconditions, DEDUP_CF, dedup_key.clone());

        mutations.push(Mutation::Put {
            storage_key: raft_storage_key(EVENTS_CF, event_key),
            value: record.encode_to_vec(),
        });
        mutations.push(Mutation::Put {
            storage_key: raft_storage_key(DEDUP_CF, dedup_key),
            value: Vec::new(),
        });
        outbox_appends.push(OutboxAppend {
            tenant_id: request.tenant_id.to_string(),
            instance_id: request.instance_id.to_string(),
            sequence: event.metadata.sequence,
            event_id: event.metadata.event_id,
        });
    }
    if let Some((snapshot_key, snapshot)) = prepared_snapshot {
        mutations.push(Mutation::Put {
            storage_key: raft_storage_key(SNAPSHOTS_CF, snapshot_key),
            value: snapshot.encode_to_vec(),
        });
    }
    mutations.push(Mutation::Put {
        storage_key: raft_storage_key(STREAM_META_CF, stream_key),
        value: request.result.version.to_be_bytes().to_vec(),
    });
    let result = command_result(request);
    mutations.push(Mutation::Put {
        storage_key: raft_storage_key(IDEMPOTENCY_CF, idempotency_key.clone()),
        value: result.encode_to_vec(),
    });
    mutations.push(Mutation::Put {
        storage_key: raft_storage_key(AUTHORIZATION_AUDIT_CF, prepared_audit.0),
        value: prepared_audit.1.encode_to_vec(),
    });
    Ok(PreparedAtomicBatch::new_with_outbox(
        request.command_id.to_string(),
        idempotency_key,
        preconditions,
        mutations,
        outbox_appends,
        result.encode_to_vec(),
    ))
}

fn prepare_encrypted_authorization_audit<C: PayloadCryptoPort>(
    crypto: &C,
    request: &CommitRequest,
) -> Result<(Vec<u8>, EncryptedAuthorizationAuditRecord), StoreError> {
    let audit = &request.authorization_audit;
    let key = authorization_audit_storage_key(&audit.tenant_id, &audit.command_id);
    let plaintext = ContractAuthorizationAuditRecord {
        decision_id: audit.decision_id.clone(),
        tenant_id: audit.tenant_id.to_string(),
        actor_id: audit.actor_id.to_string(),
        workload_id: audit.workload_id.clone(),
        action: audit.action.clone(),
        resource_ref: audit.instance_id.to_string(),
        decision: AuthorizationDecisionType::Allow.into(),
        deny_reason_code: String::new(),
        policy_version: audit.policy_version.to_string(),
        revoke_epoch: audit.revoke_epoch,
        occurred_at_epoch_ms: audit.occurred_at_epoch_ms,
        command_id: audit.command_id.to_string(),
        correlation_id: audit.correlation_id.to_string(),
        workflow_type: audit.workflow_type.to_string(),
        workflow_version: audit.workflow_version.to_string(),
        instance_id: audit.instance_id.to_string(),
        active_node_id: audit.active_node_id.clone(),
        roles: audit.roles.clone(),
        config_version: audit.config_version.to_string(),
        bundle_sequence: audit.bundle_sequence,
        matched_grant_ids: audit.matched_grant_ids.clone(),
        resource_branch_id: audit.resource_branch_id.clone().unwrap_or_default(),
        resource_branch_ancestry: audit.resource_branch_ancestry.clone(),
        organization_version: audit.organization_version,
    }
    .encode_to_vec();
    let encrypted = crypto
        .encrypt(
            EncryptionContext {
                key_scope: &audit.encryption_key_scope,
                associated_data: &key,
            },
            &plaintext,
        )
        .map_err(|_| StoreError::CryptoUnavailable)?;
    Ok((
        key,
        EncryptedAuthorizationAuditRecord {
            storage_schema_version: STORAGE_SCHEMA_VERSION,
            key_scope: encrypted.key_scope.to_string(),
            key_version: encrypted.key_version,
            key_epoch: encrypted.key_epoch,
            algorithm: encrypted.algorithm,
            nonce: encrypted.nonce,
            ciphertext: encrypted.ciphertext,
        },
    ))
}

fn load_outbox_record<C: PayloadCryptoPort>(
    db: &DB,
    crypto: &C,
    entry: OutboxEntry,
) -> Result<OutboxRecord, OutboxError> {
    let tenant_id = TenantId::new(entry.tenant_id.clone())
        .map_err(|error| OutboxError::StoreUnavailable(error.to_string()))?;
    let instance_id = InstanceId::new(entry.instance_id.clone())
        .map_err(|error| OutboxError::StoreUnavailable(error.to_string()))?;
    let event_key = event_storage_key(&tenant_id, &instance_id, entry.sequence);
    let bytes = db
        .get_cf(outbox_named_cf(db, EVENTS_CF)?, &event_key)
        .map_err(outbox_unavailable)?
        .ok_or_else(|| OutboxError::StoreUnavailable("outbox event is missing".into()))?;
    let encrypted_record = EncryptedEventRecord::decode(bytes.as_slice())
        .map_err(|error| OutboxError::StoreUnavailable(error.to_string()))?;
    let encrypted = encrypted_payload(encrypted_record)
        .map_err(|error| OutboxError::StoreUnavailable(error.to_string()))?;
    let payload = crypto
        .decrypt(&event_key, &encrypted)
        .map_err(|_| OutboxError::StoreUnavailable("outbox event cannot be decrypted".into()))?;
    let event = EventCodec::decode(&payload)
        .map_err(|error| OutboxError::StoreUnavailable(error.to_string()))?;
    Ok(OutboxRecord {
        cursor: entry.outbox_sequence,
        tenant_id: entry.tenant_id,
        instance_id: entry.instance_id,
        event_id: entry.event_id,
        correlation_id: event.metadata.correlation_id.to_string(),
        causation_command_id: event.metadata.causation_command_id.to_string(),
        payload,
    })
}

fn read_u64_value(db: &DB, family: &str, key: &[u8]) -> Result<u64, StoreError> {
    let value = db.get_cf(cf(db, family)?, key).map_err(unavailable)?;
    decode_u64_value(value.as_deref()).map_err(StoreError::CorruptData)
}

fn read_outbox_u64(db: &DB, key: &[u8]) -> Result<u64, OutboxError> {
    let value = db
        .get_cf(outbox_meta_cf(db)?, key)
        .map_err(outbox_unavailable)?;
    decode_u64_value(value.as_deref()).map_err(OutboxError::StoreUnavailable)
}

fn read_meta_u64(db: &DB, column_family: &str, key: &[u8]) -> Result<u64, String> {
    let family = cf(db, column_family).map_err(|error| error.to_string())?;
    let value = db.get_cf(family, key).map_err(|error| error.to_string())?;
    decode_u64_value(value.as_deref())
}

fn decode_u64_value(value: Option<&[u8]>) -> Result<u64, String> {
    let Some(value) = value else {
        return Ok(0);
    };
    let bytes: [u8; 8] = value
        .try_into()
        .map_err(|_| "invalid durable u64 value".to_owned())?;
    Ok(u64::from_be_bytes(bytes))
}

fn decode_outbox_cursor(key: &[u8]) -> Result<u64, OutboxError> {
    let bytes: [u8; 8] = key
        .try_into()
        .map_err(|_| OutboxError::StoreUnavailable("invalid outbox cursor key".into()))?;
    Ok(u64::from_be_bytes(bytes))
}

fn outbox_cf(db: &DB) -> Result<&rocksdb::ColumnFamily, OutboxError> {
    outbox_named_cf(db, OUTBOX_CF)
}

fn outbox_meta_cf(db: &DB) -> Result<&rocksdb::ColumnFamily, OutboxError> {
    outbox_named_cf(db, OUTBOX_META_CF)
}

fn outbox_named_cf<'a>(db: &'a DB, name: &str) -> Result<&'a rocksdb::ColumnFamily, OutboxError> {
    db.cf_handle(name).ok_or_else(|| {
        OutboxError::StoreUnavailable(format!("missing RocksDB column family {name}"))
    })
}

#[allow(clippy::needless_pass_by_value)]
fn outbox_unavailable(error: rocksdb::Error) -> OutboxError {
    OutboxError::StoreUnavailable(error.to_string())
}

fn prepare_encrypted_events<C: PayloadCryptoPort>(
    crypto: &C,
    request: &CommitRequest,
) -> Result<Vec<(EventEnvelope, EncryptedEventRecord, Vec<u8>)>, StoreError> {
    request
        .events
        .iter()
        .map(|event| {
            let key = event_storage_key(
                &request.tenant_id,
                &request.instance_id,
                event.metadata.sequence,
            );
            let encrypted = crypto
                .encrypt(
                    EncryptionContext {
                        key_scope: &event.metadata.encryption_key_scope,
                        associated_data: &key,
                    },
                    &EventCodec::encode(event),
                )
                .map_err(|_| StoreError::CryptoUnavailable)?;
            Ok((event.clone(), encrypted_record(encrypted), key))
        })
        .collect()
}

fn prepare_encrypted_snapshot<C: PayloadCryptoPort>(
    crypto: &C,
    request: &CommitRequest,
) -> Result<Option<(Vec<u8>, EncryptedSnapshotRecord)>, StoreError> {
    request
        .snapshot
        .as_ref()
        .map(|snapshot| {
            let key = snapshot_storage_key(&request.tenant_id, &request.instance_id);
            let encrypted = crypto
                .encrypt(
                    EncryptionContext {
                        key_scope: &snapshot.encryption_key_scope,
                        associated_data: &key,
                    },
                    &SnapshotCodec::encode(snapshot),
                )
                .map_err(|_| StoreError::CryptoUnavailable)?;
            Ok((
                key,
                EncryptedSnapshotRecord {
                    storage_schema_version: STORAGE_SCHEMA_VERSION,
                    snapshot_sequence: snapshot.state.sequence,
                    key_scope: encrypted.key_scope.to_string(),
                    key_version: encrypted.key_version,
                    key_epoch: encrypted.key_epoch,
                    algorithm: encrypted.algorithm,
                    nonce: encrypted.nonce,
                    ciphertext: encrypted.ciphertext,
                },
            ))
        })
        .transpose()
}

fn validate_sequences(request: &CommitRequest) -> Result<(), StoreError> {
    let first = request.events.first().map(|event| event.metadata.sequence);
    if first.is_some_and(|sequence| sequence != request.expected_version + 1)
        || request
            .events
            .windows(2)
            .any(|events| events[1].metadata.sequence != events[0].metadata.sequence + 1)
        || request.events.iter().any(|event| {
            event.metadata.tenant_id != request.tenant_id
                || event.metadata.instance_id != request.instance_id
        })
    {
        return Err(StoreError::NonContiguousSequence);
    }
    if request.snapshot.as_ref().is_some_and(|snapshot| {
        snapshot.tenant_id != request.tenant_id
            || snapshot.instance_id != request.instance_id
            || snapshot.state.sequence <= request.expected_version
            || snapshot.state.sequence > request.result.version
    }) {
        return Err(StoreError::InvalidSnapshot);
    }
    Ok(())
}

fn load_snapshot<C: PayloadCryptoPort>(
    db: &DB,
    crypto: &C,
    tenant_id: &TenantId,
    instance_id: &InstanceId,
) -> Result<Option<SnapshotEnvelope>, StoreError> {
    let key = snapshot_storage_key(tenant_id, instance_id);
    let Some(bytes) = db
        .get_cf(cf(db, SNAPSHOTS_CF)?, &key)
        .map_err(unavailable)?
    else {
        return Ok(None);
    };
    let record = EncryptedSnapshotRecord::decode(bytes.as_slice())
        .map_err(|error| StoreError::CorruptData(error.to_string()))?;
    if record.storage_schema_version != STORAGE_SCHEMA_VERSION {
        return Err(StoreError::CorruptData(
            "unsupported snapshot storage schema version".into(),
        ));
    }
    let recorded_sequence = record.snapshot_sequence;
    let encrypted = EncryptedPayload {
        key_scope: KeyScope::new(record.key_scope)
            .map_err(|error| StoreError::CorruptData(error.to_string()))?,
        key_version: record.key_version,
        key_epoch: record.key_epoch,
        algorithm: record.algorithm,
        nonce: record.nonce,
        ciphertext: record.ciphertext,
    };
    let plaintext = crypto
        .decrypt(&key, &encrypted)
        .map_err(|error| map_runtime_payload_read_error(error, &encrypted))?;
    let snapshot = SnapshotCodec::decode(&plaintext)
        .map_err(|error| StoreError::CorruptData(error.to_string()))?;
    if snapshot.tenant_id != *tenant_id
        || snapshot.instance_id != *instance_id
        || snapshot.state.sequence != recorded_sequence
    {
        return Err(StoreError::CorruptData(
            "snapshot scope or sequence does not match its storage record".into(),
        ));
    }
    Ok(Some(snapshot))
}

#[allow(clippy::needless_pass_by_value)]
fn map_runtime_payload_read_error(error: CryptoError, payload: &EncryptedPayload) -> StoreError {
    match error {
        CryptoError::KeyRevoked => StoreError::DataUnavailableForCompliance {
            key_scope: payload.key_scope.as_str().to_owned(),
            key_version: payload.key_version.clone(),
            key_epoch: payload.key_epoch,
        },
        CryptoError::KeyUnavailable
        | CryptoError::StaleKeyEpoch
        | CryptoError::EncryptionFailed
        | CryptoError::DecryptionFailed
        | CryptoError::InvalidMetadata => StoreError::CryptoUnavailable,
    }
}

fn raft_storage_key(column_family: &str, key: Vec<u8>) -> StorageKey {
    StorageKey {
        column_family: column_family.into(),
        key,
    }
}

fn add_missing_precondition(
    preconditions: &mut Vec<bpmp_raft_state_machine::Precondition>,
    column_family: &str,
    key: Vec<u8>,
) {
    preconditions.push(bpmp_raft_state_machine::Precondition {
        storage_key: raft_storage_key(column_family, key),
        expected: ExpectedValue::Missing,
    });
}

fn add_current_value_precondition(
    preconditions: &mut Vec<bpmp_raft_state_machine::Precondition>,
    column_family: &str,
    key: Vec<u8>,
    expected: Option<&[u8]>,
) {
    preconditions.push(bpmp_raft_state_machine::Precondition {
        storage_key: raft_storage_key(column_family, key),
        expected: expected.map_or(ExpectedValue::Missing, |value| {
            ExpectedValue::Digest(value_digest(value))
        }),
    });
}

fn add_current_db_precondition(
    db: &DB,
    preconditions: &mut Vec<bpmp_raft_state_machine::Precondition>,
    column_family: &str,
    key: Vec<u8>,
) -> Result<(), StoreError> {
    let current = db
        .get_cf(cf(db, column_family)?, &key)
        .map_err(unavailable)?;
    preconditions.push(bpmp_raft_state_machine::Precondition {
        storage_key: raft_storage_key(column_family, key),
        expected: current.as_deref().map_or(ExpectedValue::Missing, |value| {
            ExpectedValue::Digest(value_digest(value))
        }),
    });
    Ok(())
}

fn compensation_ledger_storage_key(
    tenant: &TenantId,
    saga_ref: &str,
    effect_sequence: u64,
    ledger_sequence: u64,
) -> Vec<u8> {
    let mut key = Vec::new();
    push_component(&mut key, tenant.as_str());
    push_component(&mut key, saga_ref);
    key.extend_from_slice(&effect_sequence.to_be_bytes());
    key.extend_from_slice(&ledger_sequence.to_be_bytes());
    key
}

fn compensation_tenant_prefix(tenant: &TenantId) -> Vec<u8> {
    let mut key = Vec::new();
    push_component(&mut key, tenant.as_str());
    key
}

fn reconciliation_storage_key(tenant: &TenantId, reconciliation_id: &str) -> Vec<u8> {
    let mut key = Vec::new();
    push_component(&mut key, tenant.as_str());
    push_component(&mut key, reconciliation_id);
    key
}

fn governance_audit_storage_key(tenant: &TenantId, command: &CommandId) -> Vec<u8> {
    let mut key = Vec::new();
    push_component(&mut key, tenant.as_str());
    push_component(&mut key, command.as_str());
    key
}

fn compensation_record(entry: &CompensationLedgerEntry, status: &str) -> CompensationLedgerRecord {
    CompensationLedgerRecord {
        tenant_id: entry.tenant_id.clone(),
        instance_id: entry.instance_id.clone(),
        saga_ref: entry.saga_ref.clone(),
        ledger_entry_id: entry.ledger_entry_id.clone(),
        effect_sequence: entry.effect_sequence,
        ledger_sequence: entry.ledger_sequence,
        side_effect_type: entry.side_effect_type.clone(),
        target_system: entry.target_system.clone(),
        handler_ref: entry.handler_ref.clone(),
        opaque_operation_ref: entry.opaque_operation_ref.clone(),
        idempotency_key: entry.idempotency_key.clone(),
        status: status.into(),
        updated_at_epoch_ms: entry.updated_at_epoch_ms,
    }
}

const fn compensation_status_name(status: CompensationStatus) -> &'static str {
    match status {
        CompensationStatus::Pending => "PENDING",
        CompensationStatus::Compensated => "COMPENSATED",
        CompensationStatus::ReconciliationRequired => "RECONCILIATION_REQUIRED",
    }
}

fn validate_pending_ledger_record(
    previous: &CompensationLedgerRecord,
    update: &CompensationLedgerEntry,
    previous_sequence: u64,
) -> Result<(), StoreError> {
    if previous.tenant_id != update.tenant_id
        || previous.instance_id != update.instance_id
        || previous.saga_ref != update.saga_ref
        || previous.ledger_entry_id != update.ledger_entry_id
        || previous.effect_sequence != update.effect_sequence
        || previous.ledger_sequence != previous_sequence
        || previous.side_effect_type != update.side_effect_type
        || previous.target_system != update.target_system
        || previous.handler_ref != update.handler_ref
        || previous.opaque_operation_ref != update.opaque_operation_ref
        || previous.idempotency_key != update.idempotency_key
        || previous.status != "PENDING"
        || update.status != CompensationStatus::ReconciliationRequired
    {
        return Err(StoreError::InvalidGovernanceTransition(format!(
            "pending ledger record {} changed after approval",
            update.ledger_entry_id
        )));
    }
    Ok(())
}

fn encrypt_governance_record<C: PayloadCryptoPort>(
    crypto: &C,
    key_scope: &KeyScope,
    storage_key: &[u8],
    plaintext: &[u8],
) -> Result<EncryptedGovernanceRecord, StoreError> {
    let encrypted = crypto
        .encrypt(
            EncryptionContext {
                key_scope,
                associated_data: storage_key,
            },
            plaintext,
        )
        .map_err(|_| StoreError::CryptoUnavailable)?;
    Ok(EncryptedGovernanceRecord {
        storage_schema_version: STORAGE_SCHEMA_VERSION,
        key_scope: encrypted.key_scope.to_string(),
        key_version: encrypted.key_version,
        key_epoch: encrypted.key_epoch,
        algorithm: encrypted.algorithm,
        nonce: encrypted.nonce,
        ciphertext: encrypted.ciphertext,
    })
}

fn decrypt_governance_record<C: PayloadCryptoPort>(
    crypto: &C,
    storage_key: &[u8],
    bytes: &[u8],
) -> Result<Vec<u8>, StoreError> {
    let record = EncryptedGovernanceRecord::decode(bytes)
        .map_err(|error| StoreError::CorruptData(error.to_string()))?;
    if record.storage_schema_version != STORAGE_SCHEMA_VERSION {
        return Err(StoreError::CorruptData(
            "unsupported governance storage schema version".into(),
        ));
    }
    crypto
        .decrypt(
            storage_key,
            &EncryptedPayload {
                key_scope: KeyScope::new(record.key_scope)
                    .map_err(|error| StoreError::CorruptData(error.to_string()))?,
                key_version: record.key_version,
                key_epoch: record.key_epoch,
                algorithm: record.algorithm,
                nonce: record.nonce,
                ciphertext: record.ciphertext,
            },
        )
        .map_err(|_| StoreError::CryptoUnavailable)
}

fn governance_audit_ref(reference: &GovernanceAuditRef) -> GovernanceApprovalAuditRef {
    GovernanceApprovalAuditRef {
        actor_id: reference.actor_id.clone(),
        approved_at_epoch_ms: reference.approved_at_epoch_ms,
        key_id: reference.key_id.clone(),
    }
}

fn encrypted_record(payload: EncryptedPayload) -> EncryptedEventRecord {
    EncryptedEventRecord {
        storage_schema_version: STORAGE_SCHEMA_VERSION,
        key_scope: payload.key_scope.to_string(),
        key_version: payload.key_version,
        key_epoch: payload.key_epoch,
        algorithm: payload.algorithm,
        nonce: payload.nonce,
        ciphertext: payload.ciphertext,
    }
}

fn encrypted_payload(record: EncryptedEventRecord) -> Result<EncryptedPayload, StoreError> {
    if record.storage_schema_version != STORAGE_SCHEMA_VERSION {
        return Err(StoreError::CorruptData(
            "unsupported storage schema version".into(),
        ));
    }
    Ok(EncryptedPayload {
        key_scope: KeyScope::new(record.key_scope)
            .map_err(|error| StoreError::CorruptData(error.to_string()))?,
        key_version: record.key_version,
        key_epoch: record.key_epoch,
        algorithm: record.algorithm,
        nonce: record.nonce,
        ciphertext: record.ciphertext,
    })
}

fn command_result(request: &CommitRequest) -> StoredCommandResult {
    StoredCommandResult {
        command_id: request.command_id.to_string(),
        version: request.result.version,
        event_ids: request.result.event_ids.clone(),
        config_version: request.result.config_version.to_string(),
        policy_version: request.result.policy_version.to_string(),
    }
}

fn stored_result(stored: StoredCommandResult) -> Result<CommittedResult, StoreError> {
    Ok(CommittedResult {
        version: stored.version,
        event_ids: stored.event_ids,
        config_version: ConfigVersion::new(stored.config_version)
            .map_err(|error| StoreError::CorruptData(error.to_string()))?,
        policy_version: PolicyVersion::new(stored.policy_version)
            .map_err(|error| StoreError::CorruptData(error.to_string()))?,
    })
}

fn read_version(db: &DB, tenant: &TenantId, instance: &InstanceId) -> Result<u64, StoreError> {
    let value = db
        .get_cf(cf(db, STREAM_META_CF)?, stream_meta_key(tenant, instance))
        .map_err(unavailable)?;
    let Some(value) = value else {
        return Ok(0);
    };
    let bytes: [u8; 8] = value
        .as_slice()
        .try_into()
        .map_err(|_| StoreError::CorruptData("invalid stream version".into()))?;
    Ok(u64::from_be_bytes(bytes))
}

fn cf<'a>(db: &'a DB, name: &str) -> Result<&'a rocksdb::ColumnFamily, StoreError> {
    db.cf_handle(name)
        .ok_or_else(|| StoreError::Unavailable(format!("missing RocksDB column family {name}")))
}

fn stream_prefix(tenant: &TenantId, instance: &InstanceId) -> Vec<u8> {
    let mut key = Vec::new();
    push_component(&mut key, tenant.as_str());
    push_component(&mut key, instance.as_str());
    key
}

fn event_storage_key(tenant: &TenantId, instance: &InstanceId, sequence: u64) -> Vec<u8> {
    let mut key = stream_prefix(tenant, instance);
    key.extend_from_slice(&sequence.to_be_bytes());
    key
}

fn remote_task_record(task: &RemoteTask) -> RemoteTaskRecord {
    RemoteTaskRecord {
        storage_schema_version: STORAGE_SCHEMA_VERSION,
        task_id: task.task_id.clone(),
        tenant_id: task.tenant_id.to_string(),
        instance_id: task.instance_id.to_string(),
        workflow_type: task.workflow_type.to_string(),
        workflow_version: task.workflow_version.to_string(),
        node_id: task.node_id.to_string(),
        task_type: task.task_type.clone(),
        activation_event_id: task.activation_event_id.clone(),
        activation_sequence: task.activation_sequence,
        activated_at_epoch_ms: task.activated_at_epoch_ms,
        correlation_id: task.correlation_id.to_string(),
        config_version: task.config_version.to_string(),
        policy_version: task.policy_version.to_string(),
        status: RemoteTaskRecordStatus::Ready.into(),
        attempts: 0,
        available_at_epoch_ms: task.activated_at_epoch_ms,
        assignment_id: String::new(),
        worker_id: String::new(),
        session_id: String::new(),
        lease_version: 0,
        lease_until_epoch_ms: 0,
        assignment_token_digest: Vec::new(),
    }
}

fn decode_remote_task_record(bytes: &[u8]) -> Result<RemoteTaskRecord, RemoteTaskError> {
    let record = RemoteTaskRecord::decode(bytes)
        .map_err(|error| RemoteTaskError::Store(error.to_string()))?;
    if record.storage_schema_version != STORAGE_SCHEMA_VERSION {
        return Err(RemoteTaskError::Store(
            "unsupported remote task storage schema version".into(),
        ));
    }
    remote_status(&record)?;
    Ok(record)
}

fn remote_status(record: &RemoteTaskRecord) -> Result<RemoteTaskRecordStatus, RemoteTaskError> {
    RemoteTaskRecordStatus::try_from(record.status)
        .map_err(|_| RemoteTaskError::Store("remote task status is invalid".into()))
        .and_then(|status| {
            if status == RemoteTaskRecordStatus::Unspecified {
                Err(RemoteTaskError::Store(
                    "remote task status is unspecified".into(),
                ))
            } else {
                Ok(status)
            }
        })
}

fn remote_task_from_record(record: &RemoteTaskRecord) -> Result<RemoteTask, RemoteTaskError> {
    Ok(RemoteTask {
        task_id: non_empty_remote(&record.task_id)?.to_owned(),
        tenant_id: TenantId::new(record.tenant_id.clone())
            .map_err(|_| RemoteTaskError::InvalidActivation)?,
        instance_id: InstanceId::new(record.instance_id.clone())
            .map_err(|_| RemoteTaskError::InvalidActivation)?,
        workflow_type: WorkflowType::new(record.workflow_type.clone())
            .map_err(|_| RemoteTaskError::InvalidActivation)?,
        workflow_version: WorkflowVersion::new(record.workflow_version.clone())
            .map_err(|_| RemoteTaskError::InvalidActivation)?,
        node_id: NodeId::new(record.node_id.clone())
            .map_err(|_| RemoteTaskError::InvalidActivation)?,
        task_type: non_empty_remote(&record.task_type)?.to_owned(),
        activation_event_id: non_empty_remote(&record.activation_event_id)?.to_owned(),
        activation_sequence: record.activation_sequence,
        activated_at_epoch_ms: record.activated_at_epoch_ms,
        correlation_id: CorrelationId::new(record.correlation_id.clone())
            .map_err(|_| RemoteTaskError::InvalidActivation)?,
        config_version: ConfigVersion::new(record.config_version.clone())
            .map_err(|_| RemoteTaskError::InvalidActivation)?,
        policy_version: PolicyVersion::new(record.policy_version.clone())
            .map_err(|_| RemoteTaskError::InvalidActivation)?,
    })
}

fn remote_claim_from_record(record: &RemoteTaskRecord) -> Result<RemoteTaskClaim, RemoteTaskError> {
    if remote_status(record)? != RemoteTaskRecordStatus::Leased
        || record.assignment_id.trim().is_empty()
        || record.worker_id.trim().is_empty()
        || record.session_id.trim().is_empty()
        || record.attempts == 0
        || record.lease_version == 0
        || record.lease_until_epoch_ms == 0
        || record.assignment_token_digest.len() != 32
    {
        return Err(RemoteTaskError::Store(
            "remote leased task metadata is invalid".into(),
        ));
    }
    Ok(RemoteTaskClaim {
        task: remote_task_from_record(record)?,
        assignment_id: record.assignment_id.clone(),
        worker_id: record.worker_id.clone(),
        session_id: record.session_id.clone(),
        attempt: record.attempts,
        lease_version: record.lease_version,
        lease_until_epoch_ms: record.lease_until_epoch_ms,
        assignment_token_digest: record.assignment_token_digest.clone(),
    })
}

fn validate_remote_task(task: &RemoteTask) -> Result<(), RemoteTaskError> {
    if task.task_id.trim().is_empty()
        || task.task_type.trim().is_empty()
        || task.activation_event_id != task.task_id
        || task.activation_sequence == 0
        || task.activated_at_epoch_ms == 0
    {
        return Err(RemoteTaskError::InvalidActivation);
    }
    Ok(())
}

fn validate_remote_claim_request(request: &RemoteTaskClaimRequest) -> Result<(), RemoteTaskError> {
    if request.task_id.trim().is_empty()
        || request.assignment_id.trim().is_empty()
        || request.worker_id.trim().is_empty()
        || request.session_id.trim().is_empty()
        || request.now_epoch_ms == 0
        || request.lease_until_epoch_ms <= request.now_epoch_ms
        || request.assignment_token_digest.len() != 32
    {
        return Err(RemoteTaskError::InvalidRequest);
    }
    Ok(())
}

fn validate_remote_lease(
    record: &RemoteTaskRecord,
    claim: &RemoteTaskClaim,
) -> Result<(), RemoteTaskError> {
    if remote_status(record)? != RemoteTaskRecordStatus::Leased
        || record.tenant_id != claim.task.tenant_id.as_str()
        || record.task_id != claim.task.task_id
        || record.assignment_id != claim.assignment_id
        || record.worker_id != claim.worker_id
        || record.session_id != claim.session_id
        || record.attempts != claim.attempt
        || record.lease_version != claim.lease_version
        || record.lease_until_epoch_ms != claim.lease_until_epoch_ms
        || record.assignment_token_digest != claim.assignment_token_digest
    {
        return Err(RemoteTaskError::StaleLease);
    }
    Ok(())
}

fn non_empty_remote(value: &str) -> Result<&str, RemoteTaskError> {
    if value.trim().is_empty() {
        Err(RemoteTaskError::InvalidActivation)
    } else {
        Ok(value)
    }
}

fn remote_task_storage_key(tenant_id: &TenantId, task_id: &str) -> Vec<u8> {
    let mut key = Vec::new();
    push_component(&mut key, tenant_id.as_str());
    push_component(&mut key, task_id);
    key
}

fn remote_task_due_index_key(due_at_epoch_ms: u64, storage_key: &[u8]) -> Vec<u8> {
    let mut key = Vec::with_capacity(8 + storage_key.len());
    key.extend_from_slice(&due_at_epoch_ms.to_be_bytes());
    key.extend_from_slice(storage_key);
    key
}

fn split_remote_due_index_key(key: &[u8]) -> Result<(u64, &[u8]), RemoteTaskError> {
    let (due, storage_key) = key
        .split_at_checked(8)
        .ok_or_else(|| RemoteTaskError::Store("remote task index key is malformed".into()))?;
    let due = <[u8; 8]>::try_from(due)
        .map(u64::from_be_bytes)
        .map_err(|_| RemoteTaskError::Store("remote task due time is malformed".into()))?;
    if storage_key.is_empty() {
        return Err(RemoteTaskError::Store(
            "remote task index has an empty storage key".into(),
        ));
    }
    Ok((due, storage_key))
}

fn remote_operation_scope(operation: &[u8], storage_key: &[u8], generation: u64) -> Vec<u8> {
    let mut scope = Vec::with_capacity(operation.len() + storage_key.len() + 10);
    scope.extend_from_slice(b"remote-task\0");
    scope.extend_from_slice(operation);
    scope.push(0);
    scope.extend_from_slice(storage_key);
    scope.extend_from_slice(&generation.to_be_bytes());
    scope
}

fn missing_precondition(column_family: &str, key: Vec<u8>) -> Precondition {
    Precondition {
        storage_key: StorageKey {
            column_family: column_family.into(),
            key,
        },
        expected: ExpectedValue::Missing,
    }
}

fn digest_precondition(column_family: &str, key: Vec<u8>, value: &[u8]) -> Precondition {
    Precondition {
        storage_key: StorageKey {
            column_family: column_family.into(),
            key,
        },
        expected: ExpectedValue::Digest(value_digest(value)),
    }
}

fn put_mutation(column_family: &str, key: Vec<u8>, value: Vec<u8>) -> Mutation {
    Mutation::Put {
        storage_key: StorageKey {
            column_family: column_family.into(),
            key,
        },
        value,
    }
}

fn delete_mutation(column_family: &str, key: Vec<u8>) -> Mutation {
    Mutation::Delete {
        storage_key: StorageKey {
            column_family: column_family.into(),
            key,
        },
    }
}

fn remote_tasks_cf(db: &DB) -> Result<&rocksdb::ColumnFamily, RemoteTaskError> {
    remote_named_cf(db, REMOTE_TASKS_CF)
}

fn remote_task_ready_index_cf(db: &DB) -> Result<&rocksdb::ColumnFamily, RemoteTaskError> {
    remote_named_cf(db, REMOTE_TASK_READY_INDEX_CF)
}

fn remote_task_lease_index_cf(db: &DB) -> Result<&rocksdb::ColumnFamily, RemoteTaskError> {
    remote_named_cf(db, REMOTE_TASK_LEASE_INDEX_CF)
}

fn remote_named_cf<'a>(
    db: &'a DB,
    name: &str,
) -> Result<&'a rocksdb::ColumnFamily, RemoteTaskError> {
    db.cf_handle(name)
        .ok_or_else(|| RemoteTaskError::Store(format!("missing RocksDB column family {name}")))
}

#[allow(clippy::needless_pass_by_value)]
fn remote_store_error(error: rocksdb::Error) -> RemoteTaskError {
    RemoteTaskError::Store(error.to_string())
}

fn sequence_from_event_key(prefix: &[u8], key: &[u8]) -> Result<u64, StoreError> {
    let sequence = key
        .strip_prefix(prefix)
        .and_then(|suffix| <&[u8; 8]>::try_from(suffix).ok())
        .ok_or_else(|| StoreError::CorruptData("invalid event storage key".into()))?;
    Ok(u64::from_be_bytes(*sequence))
}

fn snapshot_storage_key(tenant: &TenantId, instance: &InstanceId) -> Vec<u8> {
    let mut key = Vec::from(b"snapshot\0".as_slice());
    key.extend_from_slice(&stream_prefix(tenant, instance));
    key
}

fn stream_meta_key(tenant: &TenantId, instance: &InstanceId) -> Vec<u8> {
    stream_prefix(tenant, instance)
}

fn dedup_storage_key(tenant: &TenantId, event_id: &str) -> Vec<u8> {
    let mut key = Vec::new();
    push_component(&mut key, tenant.as_str());
    push_component(&mut key, event_id);
    key
}

fn idempotency_storage_key(
    tenant: &TenantId,
    actor: &ActorId,
    idempotency_key: &IdempotencyKey,
) -> Vec<u8> {
    let mut key = Vec::new();
    push_component(&mut key, tenant.as_str());
    push_component(&mut key, actor.as_str());
    push_component(&mut key, idempotency_key.as_str());
    key
}

fn authorization_audit_storage_key(tenant: &TenantId, command: &CommandId) -> Vec<u8> {
    let mut key = Vec::new();
    push_component(&mut key, tenant.as_str());
    push_component(&mut key, command.as_str());
    key
}

fn push_component(key: &mut Vec<u8>, value: &str) {
    let length = u32::try_from(value.len()).unwrap_or(u32::MAX);
    key.extend_from_slice(&length.to_be_bytes());
    key.extend_from_slice(value.as_bytes());
}

#[allow(clippy::needless_pass_by_value)]
fn unavailable(error: rocksdb::Error) -> StoreError {
    StoreError::Unavailable(error.to_string())
}

fn raft_cf<'a>(db: &'a DB, name: &str) -> Result<&'a rocksdb::ColumnFamily, AtomicStorageError> {
    db.cf_handle(name)
        .ok_or_else(|| AtomicStorageError(format!("missing RocksDB column family {name}")))
}

fn put_raft_state_metadata(
    db: &DB,
    batch: &mut WriteBatch,
    metadata: &StateMachineMetadata,
) -> Result<(), AtomicStorageError> {
    let bytes =
        serde_json::to_vec(metadata).map_err(|error| AtomicStorageError(error.to_string()))?;
    batch.put_cf(
        raft_cf(db, RAFT_STATE_META_CF)?,
        RAFT_STATE_METADATA_KEY,
        bytes,
    );
    Ok(())
}

fn sync_raft_write(db: &DB, batch: WriteBatch) -> Result<(), AtomicStorageError> {
    let mut options = WriteOptions::default();
    options.set_sync(true);
    db.write_opt(batch, &options).map_err(raft_unavailable)
}

#[allow(clippy::needless_pass_by_value)]
fn raft_unavailable(error: rocksdb::Error) -> AtomicStorageError {
    AtomicStorageError(error.to_string())
}

#[allow(clippy::needless_pass_by_value)]
fn raft_lock_error<T>(error: std::sync::PoisonError<T>) -> AtomicStorageError {
    AtomicStorageError(error.to_string())
}

fn raft_rejected(batch: &PreparedAtomicBatch, reason: String) -> ApplyResponse {
    ApplyResponse {
        command_id: batch.command_id.clone(),
        batch_digest: batch.batch_digest,
        outcome: ApplyOutcome::Rejected { reason },
        response_payload: Vec::new(),
    }
}

#[derive(Debug, Error)]
pub enum RocksDbConfigError {
    #[error("RocksDB path must not be empty")]
    EmptyPath,
    #[error("RocksDB setting {0} must be greater than zero")]
    NonPositive(&'static str),
}

#[derive(Debug, Error)]
pub enum RocksDbOpenError {
    #[error(transparent)]
    Configuration(#[from] RocksDbConfigError),
    #[error("failed to open RocksDB: {0}")]
    Open(String),
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    use bpmp_domain_core::{
        ActorId, CommandId, ConfigVersion, CorrelationId, DomainEvent, IdempotencyKey, InstanceId,
        KeyScope, Lifecycle, NodeId, PolicyVersion, TenantId, WorkflowType, WorkflowVersion,
        rehydrate,
    };
    use bpmp_engine::{
        AuthorizationAudit, EVENT_SCHEMA_VERSION, EventMetadata, GovernanceTransitionPlan,
    };
    use bpmp_governance_domain::{
        AbortAndReconcileDecision, CompensationLedgerEntry, CompensationStatus, GovernanceAuditRef,
        ReconciliationWorkItem,
    };
    use bpmp_payload_crypto::CryptoError;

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
        store.commit(request.clone()).unwrap();
        let tenant_id = request.tenant_id;
        let instance_id = request.instance_id;

        // Replay reads only the post-snapshot tail, while the history port
        // returns the full committed source stream.
        let loaded = store.load(&tenant_id, &instance_id).unwrap();
        assert_eq!(loaded.version, 1);
        assert_eq!(loaded.events.len(), 1);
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
}
