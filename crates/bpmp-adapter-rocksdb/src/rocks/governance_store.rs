use std::collections::BTreeMap;

use bpmp_contracts::storage::v1::{
    CompensationLedgerRecord, EncryptedGovernanceRecord, EncryptedSnapshotRecord,
    GovernanceApprovalAuditRef, GovernanceDecisionAuditRecord, ReconciliationWorkItemRecord,
    RemoteTaskRecordStatus, StoredCommandResult,
};
use bpmp_domain_core::{CommandId, InstanceId, KeyScope, NodeId, TenantId};
use bpmp_engine::{
    DeadLetterEntry, DeadLetterReplayError, EventCodec, GovernanceTransitionPlan, SnapshotCodec,
    StoreError,
};
use bpmp_governance_domain::{CompensationLedgerEntry, CompensationStatus, GovernanceAuditRef};
use bpmp_payload_crypto::{EncryptedPayload, EncryptionContext, PayloadCryptoPort};
use bpmp_raft_state_machine::{
    ExpectedValue, Mutation, OutboxAppend, PreparedAtomicBatch, value_digest,
};
use prost::Message;
use rocksdb::{Direction, IteratorMode};

use super::keys::{
    add_current_db_precondition, add_current_value_precondition, add_missing_precondition, cf,
    dedup_storage_key, event_storage_key, missing_precondition, put_mutation, push_component,
    raft_storage_key, remote_task_storage_key, remote_tasks_cf, snapshot_storage_key,
    stream_meta_key, unavailable,
};
use super::remote_task_store::{decode_remote_task_record, remote_status};
use super::workflow_store::encrypted_record;
use super::{
    COMPENSATION_LEDGER_CF, DEAD_LETTER_REPLAYS_CF, DEDUP_CF, EVENTS_CF, GOVERNANCE_AUDIT_CF,
    RECONCILIATION_WORK_ITEMS_CF, RocksDbWorkflowStore, SNAPSHOTS_CF, STORAGE_SCHEMA_VERSION,
    STREAM_META_CF,
};

impl<C: PayloadCryptoPort> RocksDbWorkflowStore<C> {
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

}

impl<C> RocksDbWorkflowStore<C> {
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

fn dead_letter_replay_storage_key(dead_letter_id: &str, replay_id: &str) -> Vec<u8> {
    let mut key = Vec::new();
    push_component(&mut key, dead_letter_id);
    push_component(&mut key, replay_id);
    key
}


pub(super) fn compensation_ledger_storage_key(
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

