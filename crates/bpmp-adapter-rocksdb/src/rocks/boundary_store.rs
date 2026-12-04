use std::collections::BTreeSet;

use bpmp_contracts::storage::v1::{
    BoundarySignalRecord, BoundarySubscriptionRecord, BoundaryTimerScheduleRecord,
};
use bpmp_domain_core::{
    BoundaryTimerKind, BoundaryTrigger, InstanceId, NodeId, TenantId, WorkflowType, WorkflowVersion,
};
use bpmp_engine::{
    ActiveTimerInfo, BoundaryProjectionMutation, BoundaryRuntimeError, BoundaryRuntimeStorePort,
    BoundarySignal, BoundarySignalKind, BoundarySubscriptionKey, ClaimedCorrelation, ClaimedTimer,
    ProjectedBoundarySubscription, SignalEnqueueOutcome, TimerDispatchCompletion, TimerSchedule,
};
use bpmp_payload_crypto::PayloadCryptoPort;
use bpmp_raft_state_machine::{Mutation, PreparedAtomicBatch};
use prost::Message;
use rocksdb::{DB, Direction, IteratorMode, WriteBatch, WriteOptions};

use super::keys::{
    TTL_KIND_BOUNDARY_SIGNAL, add_current_value_precondition, decode_u64_value, delete_mutation,
    digest_precondition, lifecycle_ttl_index_key, missing_precondition, push_component, put_mutation,
};
use super::{
    BOUNDARY_META_CF, BOUNDARY_PROJECTION_CHECKPOINT_KEY, BOUNDARY_SIGNAL_INDEX_CF,
    BOUNDARY_SIGNAL_SUB_INDEX_CF, BOUNDARY_SIGNALS_CF, BOUNDARY_SUBSCRIPTIONS_CF,
    BOUNDARY_TIMER_INDEX_CF, BOUNDARY_TIMER_TENANT_INDEX_CF, LIFECYCLE_TTL_INDEX_CF,
    RocksDbWorkflowStore, STORAGE_SCHEMA_VERSION,
};

impl<C> RocksDbWorkflowStore<C> {
    /// Lists active timer subscriptions for a tenant (optionally filtered to one instance)
    /// using the `boundary_timer_tenant_index` secondary index (O(K) prefix seek).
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
        let prefix = boundary_timer_tenant_prefix(tenant_id, instance_id);
        let mut result = Vec::with_capacity(cap.min(64));
        for item in self.db.iterator_cf(
            boundary_timer_tenant_index_cf(&self.db)?,
            IteratorMode::From(&prefix, Direction::Forward),
        ) {
            if result.len() >= cap {
                break;
            }
            let (storage_key, _) = item.map_err(boundary_unavailable)?;
            if !storage_key.starts_with(&prefix) {
                break;
            }
            let Some(value) = self
                .db
                .get_cf(boundary_subscriptions_cf(&self.db)?, &storage_key)
                .map_err(boundary_unavailable)?
            else {
                continue;
            };
            let record = decode_boundary_subscription(value.as_ref())?;
            if record.timer_schedule.is_none() {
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
                    storage_key.clone(),
                    record.encode_to_vec(),
                ),
                put_mutation(BOUNDARY_TIMER_INDEX_CF, new_index_key, Vec::new()),
                put_mutation(BOUNDARY_TIMER_TENANT_INDEX_CF, storage_key, Vec::new()),
            ],
            Vec::new(),
        );
        Ok((batch, previous))
    }

    /// Prepares a Raft-replicated batch that fans out a signal to every matching instance in a tenant
    /// using the `boundary_signal_subscription_index` secondary index (O(M) prefix seek).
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
        let prefix = boundary_signal_sub_index_prefix(tenant_id.as_str(), signal_ref);
        for item in self.db.iterator_cf(
            boundary_signal_sub_index_cf(&self.db)?,
            IteratorMode::From(&prefix, Direction::Forward),
        ) {
            let (key, value) = item.map_err(boundary_unavailable)?;
            if !key.starts_with(&prefix) {
                break;
            }
            let raw_instance = std::str::from_utf8(value.as_ref())
                .map_err(|error| BoundaryRuntimeError::Store(error.to_string()))?;
            if exclude_instance_id.is_some_and(|ex| raw_instance == ex.as_str()) {
                continue;
            }
            let instance_id =
                InstanceId::new(raw_instance.to_owned()).map_err(boundary_identifier_error)?;
            target_instances.insert(instance_id);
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
            mutations.push(delete_mutation(BOUNDARY_TIMER_TENANT_INDEX_CF, key.clone()));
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
        } else {
            mutations.push(put_mutation(
                LIFECYCLE_TTL_INDEX_CF,
                lifecycle_ttl_index_key(
                    TTL_KIND_BOUNDARY_SIGNAL,
                    record.occurred_at_epoch_ms,
                    &key,
                ),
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
                append_delete_secondary_index_raft_mutations(mutations, &key, &existing);
            }
            let record = subscription_to_record(subscription);
            if record.timer_schedule.is_some() {
                mutations.push(put_mutation(
                    BOUNDARY_TIMER_INDEX_CF,
                    boundary_due_index_key(record.available_at_epoch_ms, &key),
                    Vec::new(),
                ));
                mutations.push(put_mutation(
                    BOUNDARY_TIMER_TENANT_INDEX_CF,
                    key.clone(),
                    Vec::new(),
                ));
            }
            if let Some(signal_index_key) = signal_sub_index_key_for_record(&record, &key) {
                mutations.push(put_mutation(
                    BOUNDARY_SIGNAL_SUB_INDEX_CF,
                    signal_index_key,
                    record.instance_id.as_bytes().to_vec(),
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
                append_delete_secondary_index_raft_mutations(mutations, &storage_key, &record);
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
                    append_delete_secondary_index_raft_mutations(mutations, &storage_key, &record);
                    mutations.push(delete_mutation(BOUNDARY_SUBSCRIPTIONS_CF, storage_key));
                }
            }
        }
        BoundaryProjectionMutation::RemoveInstance {
            tenant_id,
            instance_id,
        } => {
            for (storage_key, record) in scan_boundary_subscriptions(db, tenant_id, instance_id)? {
                append_delete_secondary_index_raft_mutations(mutations, &storage_key, &record);
                mutations.push(delete_mutation(BOUNDARY_SUBSCRIPTIONS_CF, storage_key));
            }
        }
    }
    Ok(())
}

fn append_delete_secondary_index_raft_mutations(
    mutations: &mut Vec<Mutation>,
    storage_key: &[u8],
    record: &BoundarySubscriptionRecord,
) {
    if record.timer_schedule.is_some() {
        mutations.push(delete_mutation(
            BOUNDARY_TIMER_INDEX_CF,
            boundary_due_index_key(record.available_at_epoch_ms, storage_key),
        ));
        mutations.push(delete_mutation(
            BOUNDARY_TIMER_TENANT_INDEX_CF,
            storage_key.to_vec(),
        ));
    }
    if let Some(signal_index_key) = signal_sub_index_key_for_record(record, storage_key) {
        mutations.push(delete_mutation(
            BOUNDARY_SIGNAL_SUB_INDEX_CF,
            signal_index_key,
        ));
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
            batch.delete_cf(boundary_timer_tenant_index_cf(&self.db)?, &key);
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
        batch.put_cf(boundary_timer_tenant_index_cf(&self.db)?, &storage_key, []);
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
                match mutation {
                    Mutation::Put { storage_key, value } => {
                        if let Some(cf) = self.db.cf_handle(&storage_key.column_family) {
                            batch.put_cf(cf, &storage_key.key, value);
                        }
                    }
                    Mutation::Delete { storage_key } => {
                        if let Some(cf) = self.db.cf_handle(&storage_key.column_family) {
                            batch.delete_cf(cf, &storage_key.key);
                        }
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
                delete_secondary_index_entries(db, batch, &key, &existing)?;
            }
            let record = subscription_to_record(subscription);
            if record.timer_schedule.is_some() {
                batch.put_cf(
                    boundary_timer_index_cf(db)?,
                    boundary_due_index_key(record.available_at_epoch_ms, &key),
                    [],
                );
                batch.put_cf(boundary_timer_tenant_index_cf(db)?, &key, []);
            }
            if let Some(signal_index_key) = signal_sub_index_key_for_record(&record, &key) {
                batch.put_cf(
                    boundary_signal_sub_index_cf(db)?,
                    signal_index_key,
                    record.instance_id.as_bytes(),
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

fn delete_secondary_index_entries(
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
        batch.delete_cf(boundary_timer_tenant_index_cf(db)?, storage_key);
    }
    if let Some(signal_index_key) = signal_sub_index_key_for_record(record, storage_key) {
        batch.delete_cf(boundary_signal_sub_index_cf(db)?, signal_index_key);
    }
    Ok(())
}

fn delete_boundary_subscription_record(
    db: &DB,
    batch: &mut WriteBatch,
    storage_key: &[u8],
    record: &BoundarySubscriptionRecord,
) -> Result<(), BoundaryRuntimeError> {
    delete_secondary_index_entries(db, batch, storage_key, record)?;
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
    } else {
        batch.put_cf(
            boundary_named_cf(db, LIFECYCLE_TTL_INDEX_CF)?,
            lifecycle_ttl_index_key(
                TTL_KIND_BOUNDARY_SIGNAL,
                record.occurred_at_epoch_ms,
                &key,
            ),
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
        BoundaryTrigger::Cancel => (9, String::new()),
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
        9 => Ok(BoundaryTrigger::Cancel),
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

fn boundary_timer_tenant_prefix(tenant: &TenantId, instance: Option<&InstanceId>) -> Vec<u8> {
    let mut key = Vec::new();
    push_component(&mut key, tenant.as_str());
    if let Some(instance) = instance {
        push_component(&mut key, instance.as_str());
    }
    key
}

fn boundary_signal_sub_index_prefix(tenant_id: &str, signal_ref: &str) -> Vec<u8> {
    let mut key = Vec::new();
    push_component(&mut key, tenant_id);
    push_component(&mut key, signal_ref);
    key
}

fn signal_sub_index_key_for_record(
    record: &BoundarySubscriptionRecord,
    storage_key: &[u8],
) -> Option<Vec<u8>> {
    if record.trigger_kind == 6 && !record.trigger_reference.is_empty() {
        let mut key = boundary_signal_sub_index_prefix(&record.tenant_id, &record.trigger_reference);
        key.extend_from_slice(storage_key);
        Some(key)
    } else {
        None
    }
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

fn boundary_timer_tenant_index_cf(db: &DB) -> Result<&rocksdb::ColumnFamily, BoundaryRuntimeError> {
    boundary_named_cf(db, BOUNDARY_TIMER_TENANT_INDEX_CF)
}

fn boundary_signals_cf(db: &DB) -> Result<&rocksdb::ColumnFamily, BoundaryRuntimeError> {
    boundary_named_cf(db, BOUNDARY_SIGNALS_CF)
}

fn boundary_signal_index_cf(db: &DB) -> Result<&rocksdb::ColumnFamily, BoundaryRuntimeError> {
    boundary_named_cf(db, BOUNDARY_SIGNAL_INDEX_CF)
}

fn boundary_signal_sub_index_cf(db: &DB) -> Result<&rocksdb::ColumnFamily, BoundaryRuntimeError> {
    boundary_named_cf(db, BOUNDARY_SIGNAL_SUB_INDEX_CF)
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

