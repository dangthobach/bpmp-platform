use bpmp_contracts::storage::v1::{OutboxEntry, RemoteTaskRecord, RemoteTaskRecordStatus};
use bpmp_domain_core::{
    ConfigVersion, CorrelationId, InstanceId, NodeId, PolicyVersion, TenantId, WorkflowType,
    WorkflowVersion,
};
use bpmp_engine::{
    CallActivityRuntimeError, CallActivityRuntimeStorePort, LocalTaskRuntimeError,
    LocalTaskRuntimeStorePort, OutboxError, OutboxRecord, OutboxStorePort, RemoteTask,
    RemoteTaskClaim, RemoteTaskClaimRequest, RemoteTaskError, SignalBroadcastError,
    SignalBroadcastStorePort,
};
use bpmp_payload_crypto::PayloadCryptoPort;
use bpmp_raft_state_machine::PreparedAtomicBatch;
use prost::Message;
use rocksdb::{Direction, IteratorMode, WriteOptions};

use super::keys::{
    add_current_value_precondition, cf, decode_outbox_cursor, delete_mutation, digest_precondition,
    missing_precondition, outbox_cf, outbox_meta_cf, outbox_unavailable, put_mutation,
    read_meta_u64, read_outbox_u64, remote_operation_scope, remote_store_error,
    remote_task_due_index_key, remote_task_lease_index_cf, remote_task_ready_index_cf,
    remote_task_storage_key, remote_tasks_cf, split_remote_due_index_key,
};
use super::workflow_store::load_outbox_record;
use super::{
    CALL_ACTIVITY_CHECKPOINT_KEY, LOCAL_TASK_CHECKPOINT_KEY, LOCAL_TASK_META_CF,
    OUTBOX_CHECKPOINT_KEY, OUTBOX_META_CF, OUTBOX_TAIL_KEY, REMOTE_TASK_LEASE_INDEX_CF,
    REMOTE_TASK_READY_INDEX_CF, REMOTE_TASKS_CF, RocksDbWorkflowStore,
    SIGNAL_BROADCAST_CHECKPOINT_KEY, STORAGE_SCHEMA_VERSION,
};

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

pub(super) fn decode_remote_task_record(bytes: &[u8]) -> Result<RemoteTaskRecord, RemoteTaskError> {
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

pub(super) fn remote_status(record: &RemoteTaskRecord) -> Result<RemoteTaskRecordStatus, RemoteTaskError> {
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

