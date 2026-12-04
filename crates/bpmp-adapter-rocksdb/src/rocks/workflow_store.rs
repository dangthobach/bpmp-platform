use std::collections::BTreeSet;

use bpmp_authz_contracts::authorization::v1::{
    AuthorizationAuditRecord as ContractAuthorizationAuditRecord, AuthorizationDecisionType,
};
use bpmp_contracts::storage::v1::{
    EncryptedAuthorizationAuditRecord, EncryptedEventRecord, EncryptedSnapshotRecord, OutboxEntry,
    StoredCommandResult,
};
use bpmp_domain_core::{
    ActorId, CommandId, ConfigVersion, DomainEvent, IdempotencyKey, InstanceId, KeyScope,
    PolicyVersion, TenantId,
};
use bpmp_engine::{
    CommitOutcome, CommitRequest, CommittedResult, EventCodec, EventEnvelope, HistoryPage,
    HistoryReadPort, LoadedInstance, OutboxError, OutboxRecord, SnapshotCodec, SnapshotEnvelope,
    StoreError, WorkflowStorePort,
};
use bpmp_payload_crypto::{CryptoError, EncryptedPayload, EncryptionContext, PayloadCryptoPort};
use bpmp_raft_state_machine::{
    ApplyOutcome, ApplyResponse, Mutation, OutboxAppend, PreparedAtomicBatch,
};
use prost::Message;
use rocksdb::{DB, Direction, IteratorMode, WriteBatch, WriteOptions};

use super::keys::{
    TTL_KIND_DEDUP, TTL_KIND_IDEMPOTENCY, add_current_db_precondition,
    add_current_value_precondition, add_missing_precondition, authorization_audit_storage_key, cf,
    completed_instance_index_key, dedup_storage_key, event_storage_key, idempotency_storage_key,
    lifecycle_ttl_index_key, outbox_named_cf, outbox_unavailable, raft_storage_key, read_u64_value,
    read_version, sequence_from_event_key, snapshot_storage_key, stream_meta_key, stream_prefix,
    unavailable,
};
use super::lifecycle::ArchivedInstanceMeta;
use super::{
    AUTHORIZATION_AUDIT_CF, COMPLETED_INSTANCE_INDEX_CF, DEDUP_CF, EVENTS_CF, IDEMPOTENCY_CF,
    LIFECYCLE_TTL_INDEX_CF, OUTBOX_CF, OUTBOX_META_CF, OUTBOX_TAIL_KEY, RocksDbWorkflowStore,
    SNAPSHOTS_CF, STORAGE_SCHEMA_VERSION, STREAM_META_CF, WorkflowCommitPreparation,
};

impl<C: PayloadCryptoPort> RocksDbWorkflowStore<C> {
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
    let stream_key_prefix = stream_prefix(&request.tenant_id, &request.instance_id);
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
        batch.put_cf(cf(db, DEDUP_CF)?, &dedup_key, []);
        batch.put_cf(
            cf(db, LIFECYCLE_TTL_INDEX_CF)?,
            lifecycle_ttl_index_key(
                TTL_KIND_DEDUP,
                event.metadata.occurred_at_epoch_ms,
                &dedup_key,
            ),
            [],
        );
        if let Some(terminal_kind) = terminal_event_kind(&event.event) {
            let meta = ArchivedInstanceMeta {
                tenant_id: request.tenant_id.to_string(),
                instance_id: request.instance_id.to_string(),
                workflow_type: event.metadata.workflow_type.to_string(),
                workflow_version: event.metadata.workflow_version.to_string(),
                final_sequence: request.result.version,
                terminal_kind: terminal_kind.to_owned(),
                completed_at_epoch_ms: event.metadata.occurred_at_epoch_ms,
                archived_at_epoch_ms: 0,
            };
            let meta_bytes = serde_json::to_vec(&meta)
                .map_err(|error| StoreError::Unavailable(error.to_string()))?;
            batch.put_cf(
                cf(db, COMPLETED_INSTANCE_INDEX_CF)?,
                completed_instance_index_key(
                    event.metadata.occurred_at_epoch_ms,
                    &stream_key_prefix,
                ),
                meta_bytes,
            );
        }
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
    let idem_key = idempotency_storage_key(
        &request.tenant_id,
        &request.actor_id,
        &request.idempotency_key,
    );
    batch.put_cf(
        cf(db, IDEMPOTENCY_CF)?,
        &idem_key,
        command_result(request).encode_to_vec(),
    );
    batch.put_cf(
        cf(db, LIFECYCLE_TTL_INDEX_CF)?,
        lifecycle_ttl_index_key(
            TTL_KIND_IDEMPOTENCY,
            request.authorization_audit.occurred_at_epoch_ms,
            &idem_key,
        ),
        [],
    );
    batch.put_cf(
        cf(db, AUTHORIZATION_AUDIT_CF)?,
        prepared_audit.0,
        prepared_audit.1.encode_to_vec(),
    );
    Ok(batch)
}

const fn terminal_event_kind(event: &DomainEvent) -> Option<&'static str> {
    match event {
        DomainEvent::WorkflowCompleted { .. } => Some("completed"),
        DomainEvent::WorkflowCancelled { .. } => Some("cancelled"),
        DomainEvent::WorkflowTerminatedForCompliance { .. } => Some("terminated_for_compliance"),
        _ => None,
    }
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
            storage_key: raft_storage_key(
                LIFECYCLE_TTL_INDEX_CF,
                lifecycle_ttl_index_key(
                    TTL_KIND_DEDUP,
                    event.metadata.occurred_at_epoch_ms,
                    &dedup_key,
                ),
            ),
            value: Vec::new(),
        });
        mutations.push(Mutation::Put {
            storage_key: raft_storage_key(DEDUP_CF, dedup_key),
            value: Vec::new(),
        });
        if let Some(terminal_kind) = terminal_event_kind(&event.event) {
            let meta = ArchivedInstanceMeta {
                tenant_id: request.tenant_id.to_string(),
                instance_id: request.instance_id.to_string(),
                workflow_type: event.metadata.workflow_type.to_string(),
                workflow_version: event.metadata.workflow_version.to_string(),
                final_sequence: request.result.version,
                terminal_kind: terminal_kind.to_owned(),
                completed_at_epoch_ms: event.metadata.occurred_at_epoch_ms,
                archived_at_epoch_ms: 0,
            };
            let meta_bytes = serde_json::to_vec(&meta)
                .map_err(|error| StoreError::Unavailable(error.to_string()))?;
            mutations.push(Mutation::Put {
                storage_key: raft_storage_key(
                    COMPLETED_INSTANCE_INDEX_CF,
                    completed_instance_index_key(event.metadata.occurred_at_epoch_ms, &stream_key),
                ),
                value: meta_bytes,
            });
        }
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
        storage_key: raft_storage_key(
            LIFECYCLE_TTL_INDEX_CF,
            lifecycle_ttl_index_key(
                TTL_KIND_IDEMPOTENCY,
                request.authorization_audit.occurred_at_epoch_ms,
                &idempotency_key,
            ),
        ),
        value: Vec::new(),
    });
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

pub(super) fn load_outbox_record<C: PayloadCryptoPort>(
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
pub(super) fn map_runtime_payload_read_error(error: CryptoError, payload: &EncryptedPayload) -> StoreError {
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


pub(super) fn encrypted_record(payload: EncryptedPayload) -> EncryptedEventRecord {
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

