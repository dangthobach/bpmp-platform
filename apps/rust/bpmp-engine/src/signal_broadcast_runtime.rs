//! Tenant-wide BPMN Signal broadcast coordinator.
//!
//! Tails the committed outbox after an independent durable checkpoint and fans out
//! [`DomainEvent::SignalBroadcasted`] events to all matching armed `BoundaryTrigger::Signal`
//! subscriptions within the same tenant (excluding the originating instance, whose local
//! subscriptions are already resolved synchronously inside `decide()`).

use std::sync::Arc;

use bpmp_domain_core::DomainEvent;
use thiserror::Error;

use crate::{
    BoundaryPolicyHandle, BoundaryRuntimeError, BoundaryRuntimeStorePort, EventCodec, OutboxError,
    OutboxStorePort,
};

#[allow(clippy::missing_errors_doc)]
pub trait SignalBroadcastStorePort: Send + Sync {
    fn signal_broadcast_checkpoint(&self) -> Result<u64, SignalBroadcastError>;

    fn checkpoint_signal_broadcast(
        &self,
        expected: u64,
        committed: u64,
    ) -> Result<(), SignalBroadcastError>;
}

impl<T: SignalBroadcastStorePort + ?Sized> SignalBroadcastStorePort for Arc<T> {
    fn signal_broadcast_checkpoint(&self) -> Result<u64, SignalBroadcastError> {
        (**self).signal_broadcast_checkpoint()
    }

    fn checkpoint_signal_broadcast(
        &self,
        expected: u64,
        committed: u64,
    ) -> Result<(), SignalBroadcastError> {
        (**self).checkpoint_signal_broadcast(expected, committed)
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct SignalBroadcastRunOutcome {
    pub scanned: usize,
    pub broadcasted: usize,
    pub matched_instances: u32,
    pub enqueued_signals: u32,
    pub checkpoint: u64,
}

pub struct SignalBroadcastCoordinator<O, S, B> {
    outbox: O,
    checkpoint_store: S,
    boundary_store: B,
    policy: BoundaryPolicyHandle,
    batch_size: usize,
}

impl<O, S, B> SignalBroadcastCoordinator<O, S, B>
where
    O: OutboxStorePort,
    S: SignalBroadcastStorePort,
    B: BoundaryRuntimeStorePort,
{
    /// Creates a bounded tenant-wide signal broadcast coordinator.
    ///
    /// # Errors
    ///
    /// Returns [`SignalBroadcastError::InvalidConfiguration`] when `batch_size` is zero.
    pub fn new(
        outbox: O,
        checkpoint_store: S,
        boundary_store: B,
        policy: BoundaryPolicyHandle,
        batch_size: usize,
    ) -> Result<Self, SignalBroadcastError> {
        if batch_size == 0 {
            return Err(SignalBroadcastError::InvalidConfiguration);
        }
        Ok(Self {
            outbox,
            checkpoint_store,
            boundary_store,
            policy,
            batch_size,
        })
    }

    /// Processes at most one committed outbox batch and advances the durable checkpoint.
    ///
    /// # Errors
    ///
    /// Returns a typed error when outbox reading, event decoding, signal fan-out,
    /// or checkpoint compare-and-swap fails.
    pub fn run_once(&self) -> Result<SignalBroadcastRunOutcome, SignalBroadcastError> {
        let mut checkpoint = self.checkpoint_store.signal_broadcast_checkpoint()?;
        let records = self.outbox.read_after(checkpoint, self.batch_size)?;
        if records.len() > self.batch_size {
            return Err(SignalBroadcastError::AdapterBatchLimitExceeded);
        }
        let policy = self.policy.snapshot()?;
        let max_targets = policy.max_signal_broadcast_targets as usize;
        let mut broadcasted = 0_usize;
        let mut matched_instances = 0_u32;
        let mut enqueued_signals = 0_u32;

        for record in &records {
            if record.cursor <= checkpoint {
                return Err(SignalBroadcastError::NonContiguousOutbox);
            }
            let envelope = EventCodec::decode(&record.payload)
                .map_err(|error| SignalBroadcastError::CorruptEvent(error.to_string()))?;
            if let DomainEvent::SignalBroadcasted {
                signal_ref,
                occurred_at_epoch_ms,
                ..
            } = &envelope.event
            {
                let signal_id = format!("broadcast:{}", envelope.metadata.event_id);
                let (matched, enqueued) = self.boundary_store.broadcast_signal(
                    &envelope.metadata.tenant_id,
                    &signal_id,
                    signal_ref,
                    Some(&envelope.metadata.instance_id),
                    *occurred_at_epoch_ms,
                    "signal-broadcast-coordinator",
                    max_targets,
                )?;
                broadcasted += 1;
                matched_instances = matched_instances.saturating_add(matched);
                enqueued_signals = enqueued_signals.saturating_add(enqueued);
            }
            self.checkpoint_store
                .checkpoint_signal_broadcast(checkpoint, record.cursor)?;
            checkpoint = record.cursor;
        }

        Ok(SignalBroadcastRunOutcome {
            scanned: records.len(),
            broadcasted,
            matched_instances,
            enqueued_signals,
            checkpoint,
        })
    }
}

#[derive(Debug, Error, Clone, Eq, PartialEq)]
pub enum SignalBroadcastError {
    #[error("signal broadcast coordinator configuration is invalid")]
    InvalidConfiguration,
    #[error("outbox adapter exceeded configured batch limit")]
    AdapterBatchLimitExceeded,
    #[error("signal broadcast outbox records are not contiguous")]
    NonContiguousOutbox,
    #[error("signal broadcast event is corrupt: {0}")]
    CorruptEvent(String),
    #[error("signal broadcast checkpoint compare-and-swap failed")]
    CheckpointConflict,
    #[error("signal broadcast store failed: {0}")]
    Store(String),
    #[error(transparent)]
    Outbox(#[from] OutboxError),
    #[error(transparent)]
    Boundary(#[from] BoundaryRuntimeError),
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use bpmp_domain_core::{
        ActorId, BoundaryRuntimePolicy, BoundaryTrigger, CommandId, ConfigVersion, CorrelationId,
        DEFAULT_MAX_SIGNAL_BROADCAST_TARGETS, DomainEvent, InstanceId, KeyScope, NodeId,
        PolicyVersion, TenantId, WorkflowType, WorkflowVersion,
    };

    use super::*;
    use crate::memory::{InMemoryBoundaryRuntimeStore, InMemoryWorkflowStore};
    use crate::{
        BoundaryProjectionMutation, BoundarySubscriptionKey, EVENT_SCHEMA_VERSION, EventMetadata,
        OutboxRecord, ProjectedBoundarySubscription,
    };

    struct StaticOutbox(Vec<OutboxRecord>);
    impl OutboxStorePort for StaticOutbox {
        fn publisher_checkpoint(&self) -> Result<u64, OutboxError> {
            Ok(0)
        }
        fn read_after(&self, cursor: u64, limit: usize) -> Result<Vec<OutboxRecord>, OutboxError> {
            Ok(self
                .0
                .iter()
                .filter(|r| r.cursor > cursor)
                .take(limit)
                .cloned()
                .collect())
        }
        fn checkpoint(&self, _: u64, _: u64) -> Result<(), OutboxError> {
            Ok(())
        }
    }

    struct MemBroadcastCheckpoint(std::sync::Mutex<u64>);
    impl SignalBroadcastStorePort for MemBroadcastCheckpoint {
        fn signal_broadcast_checkpoint(&self) -> Result<u64, SignalBroadcastError> {
            Ok(*self.0.lock().unwrap())
        }
        fn checkpoint_signal_broadcast(
            &self,
            expected: u64,
            committed: u64,
        ) -> Result<(), SignalBroadcastError> {
            let mut guard = self.0.lock().unwrap();
            if *guard != expected {
                return Err(SignalBroadcastError::CheckpointConflict);
            }
            *guard = committed;
            Ok(())
        }
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn signal_broadcast_coordinator_fans_out_to_matching_tenant_instances_and_skips_origin() {
        let tenant_a = TenantId::new("tenant-a").unwrap();
        let tenant_b = TenantId::new("tenant-b").unwrap();
        let origin = InstanceId::new("inst-origin").unwrap();
        let listener_1 = InstanceId::new("inst-1").unwrap();
        let listener_2 = InstanceId::new("inst-2").unwrap();
        let other_tenant = InstanceId::new("inst-other").unwrap();

        let boundary_store = Arc::new(InMemoryBoundaryRuntimeStore::default());
        let mk_sub = |tenant: &TenantId, instance: &InstanceId| {
            BoundaryProjectionMutation::Upsert(ProjectedBoundarySubscription {
                key: BoundarySubscriptionKey {
                    tenant_id: tenant.clone(),
                    instance_id: instance.clone(),
                    boundary_event_id: NodeId::new("catch-alert").unwrap(),
                },
                attached_node_id: NodeId::new("catch-alert").unwrap(),
                target_node_id: NodeId::new("handle-alert").unwrap(),
                cancel_activity: true,
                trigger: BoundaryTrigger::Signal {
                    signal_ref: "price_drop".into(),
                },
                armed_at_epoch_ms: 100,
                armed_event_id: "ev-arm".into(),
                timer_schedule: None,
                workflow_type: WorkflowType::new("wf").unwrap(),
                workflow_version: WorkflowVersion::new("1").unwrap(),
            })
        };
        boundary_store
            .apply_projection(
                0,
                4,
                &[
                    mk_sub(&tenant_a, &origin),
                    mk_sub(&tenant_a, &listener_1),
                    mk_sub(&tenant_a, &listener_2),
                    mk_sub(&tenant_b, &other_tenant),
                ],
            )
            .unwrap();

        let envelope = crate::EventEnvelope {
            metadata: EventMetadata {
                event_id: "ev-broadcast-1".into(),
                tenant_id: tenant_a.clone(),
                instance_id: origin,
                sequence: 2,
                schema_version: EVENT_SCHEMA_VERSION,
                correlation_id: CorrelationId::new("corr-1").unwrap(),
                causation_command_id: CommandId::new("cmd-1").unwrap(),
                occurred_at_epoch_ms: 500,
                config_version: ConfigVersion::new("cfg-1").unwrap(),
                policy_version: PolicyVersion::new("pol-1").unwrap(),
                actor_id: ActorId::new("actor-1").unwrap(),
                encryption_key_scope: KeyScope::new("tenant-a/op").unwrap(),
                workflow_type: WorkflowType::new("wf").unwrap(),
                workflow_version: WorkflowVersion::new("1").unwrap(),
            }    project_id: None,
            },
            event: DomainEvent::SignalBroadcasted {
                origin_node_id: NodeId::new("throw-sig").unwrap(),
                signal_ref: "price_drop".into(),
                variables: BTreeMap::new(),
                occurred_at_epoch_ms: 500,
            },
        };
        let outbox = StaticOutbox(vec![OutboxRecord {
            cursor: 1,
            tenant_id: "tenant-a".into(),
            instance_id: "inst-origin".into(),
            event_id: "ev-broadcast-1".into(),
            correlation_id: "corr-1".into(),
            causation_command_id: "cmd-1".into(),
            payload: EventCodec::encode(&envelope),
        }]);
        let checkpoint_store = Arc::new(MemBroadcastCheckpoint(std::sync::Mutex::new(0)));
        let policy = BoundaryPolicyHandle::new(BoundaryRuntimePolicy {
            projection_batch_size: 32,
            dispatch_batch_size: 32,
            max_dispatch_attempts: 3,
            retry_delay_ms: 1_000,
            lease_duration_ms: 30_000,
            max_timer_horizon_ms: 86_400_000,
            max_expression_bytes: 1_024,
            worker_id: "w-1".into(),
            max_signal_id_bytes: 128,
            max_reference_bytes: 256,
            max_subscriptions_per_instance: 64,
            max_signal_broadcast_targets: DEFAULT_MAX_SIGNAL_BROADCAST_TARGETS,
        });
        let coordinator = SignalBroadcastCoordinator::new(
            outbox,
            Arc::clone(&checkpoint_store),
            Arc::clone(&boundary_store),
            policy,
            16,
        )
        .unwrap();

        let outcome = coordinator.run_once().unwrap();
        assert_eq!(outcome.scanned, 1);
        assert_eq!(outcome.broadcasted, 1);
        assert_eq!(outcome.matched_instances, 2);
        assert_eq!(outcome.enqueued_signals, 2);
        assert_eq!(outcome.checkpoint, 1);

        // Both waiting instances in tenant-a can now claim their correlated signal.
        let claims = boundary_store
            .claim_correlations(500, 10_000, "w-1", 10, 64)
            .unwrap();
        assert_eq!(claims.len(), 2);
        assert!(claims.iter().all(|c| c.subscription.is_some()));
        assert!(claims.iter().all(|c| c.signal.tenant_id == tenant_a));

        // Verify InMemoryWorkflowStore also implements SignalBroadcastStorePort cleanly.
        let mem_store = InMemoryWorkflowStore::default();
        assert_eq!(mem_store.signal_broadcast_checkpoint().unwrap(), 0);
    }
}
