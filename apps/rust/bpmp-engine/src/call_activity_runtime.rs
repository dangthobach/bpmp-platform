use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use bpmp_domain_core::{
    CommandId, ConfigVersion, CorrelationId, DomainEvent, IdempotencyKey, InstanceId, NodeId,
    PolicyVersion, TenantId, WorkflowType, WorkflowValue, WorkflowVersion, rehydrate,
};
use thiserror::Error;

use crate::call_activity_propagation::{
    CallActivityLink, CallActivityRegistry, CallActivityState, ChildSignalOutcome,
};
use crate::{EventCodec, OutboxError, OutboxStorePort, StoreError, WorkflowStorePort};

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ChildWorkflowStartRequest {
    pub cursor: u64,
    pub source_event_id: String,
    pub tenant_id: TenantId,
    pub parent_instance_id: InstanceId,
    pub root_instance_id: InstanceId,
    pub parent_call_activity_node_id: NodeId,
    pub child_instance_id: InstanceId,
    pub called_workflow: WorkflowType,
    pub called_version: Option<WorkflowVersion>,
    pub input_variables: BTreeMap<String, WorkflowValue>,
    pub command_id: CommandId,
    pub idempotency_key: IdempotencyKey,
    pub correlation_id: CorrelationId,
    pub occurred_at_epoch_ms: u64,
    pub config_version: ConfigVersion,
    pub policy_version: PolicyVersion,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ParentCallActivityCompletionRequest {
    pub cursor: u64,
    pub source_event_id: String,
    pub tenant_id: TenantId,
    pub parent_instance_id: InstanceId,
    pub parent_call_activity_node_id: NodeId,
    pub child_instance_id: InstanceId,
    pub outputs: BTreeMap<String, WorkflowValue>,
    pub command_id: CommandId,
    pub idempotency_key: IdempotencyKey,
    pub correlation_id: CorrelationId,
    pub occurred_at_epoch_ms: u64,
    pub config_version: ConfigVersion,
    pub policy_version: PolicyVersion,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ChildWorkflowCancelRequest {
    pub cursor: u64,
    pub source_event_id: String,
    pub tenant_id: TenantId,
    pub child_instance_id: InstanceId,
    pub reason: String,
    pub command_id: CommandId,
    pub idempotency_key: IdempotencyKey,
    pub correlation_id: CorrelationId,
    pub occurred_at_epoch_ms: u64,
    pub config_version: ConfigVersion,
    pub policy_version: PolicyVersion,
}

#[allow(clippy::missing_errors_doc)]
pub trait CallActivityRuntimeStorePort: Send + Sync {
    fn call_activity_checkpoint(&self) -> Result<u64, CallActivityRuntimeError>;
    fn checkpoint_call_activity(
        &self,
        expected: u64,
        committed: u64,
    ) -> Result<(), CallActivityRuntimeError>;
}

impl<T: CallActivityRuntimeStorePort + ?Sized> CallActivityRuntimeStorePort for Arc<T> {
    fn call_activity_checkpoint(&self) -> Result<u64, CallActivityRuntimeError> {
        (**self).call_activity_checkpoint()
    }

    fn checkpoint_call_activity(
        &self,
        expected: u64,
        committed: u64,
    ) -> Result<(), CallActivityRuntimeError> {
        (**self).checkpoint_call_activity(expected, committed)
    }
}

#[allow(clippy::missing_errors_doc)]
pub trait CallActivityDispatcherPort: Send + Sync {
    fn start_child_workflow(
        &self,
        request: &ChildWorkflowStartRequest,
    ) -> Result<(), CallActivityRuntimeError>;

    fn complete_call_activity(
        &self,
        request: &ParentCallActivityCompletionRequest,
    ) -> Result<(), CallActivityRuntimeError>;

    fn cancel_child_workflow(
        &self,
        request: &ChildWorkflowCancelRequest,
    ) -> Result<(), CallActivityRuntimeError>;
}

impl<T: CallActivityDispatcherPort + ?Sized> CallActivityDispatcherPort for Arc<T> {
    fn start_child_workflow(
        &self,
        request: &ChildWorkflowStartRequest,
    ) -> Result<(), CallActivityRuntimeError> {
        (**self).start_child_workflow(request)
    }

    fn complete_call_activity(
        &self,
        request: &ParentCallActivityCompletionRequest,
    ) -> Result<(), CallActivityRuntimeError> {
        (**self).complete_call_activity(request)
    }

    fn cancel_child_workflow(
        &self,
        request: &ChildWorkflowCancelRequest,
    ) -> Result<(), CallActivityRuntimeError> {
        (**self).cancel_child_workflow(request)
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct CallActivityRunOutcome {
    pub scanned: usize,
    pub dispatched: usize,
    pub checkpoint: u64,
}

/// Outbox-driven coordinator that orchestrates cross-instance parent/child
/// `CallActivity` lifecycles with deterministic idempotent command identities.
pub struct CallActivityCoordinator<O, S, W, D> {
    outbox: O,
    state: S,
    workflow_store: W,
    dispatcher: D,
    hierarchy: Mutex<CallActivityRegistry>,
    batch_size: usize,
}

impl<O, S, W, D> CallActivityCoordinator<O, S, W, D>
where
    O: OutboxStorePort,
    S: CallActivityRuntimeStorePort,
    W: WorkflowStorePort,
    D: CallActivityDispatcherPort,
{
    /// Creates a bounded `CallActivity` coordinator.
    ///
    /// # Errors
    ///
    /// Returns [`CallActivityRuntimeError::InvalidConfiguration`] if `batch_size` is zero.
    pub fn new(
        outbox: O,
        state: S,
        workflow_store: W,
        dispatcher: D,
        batch_size: usize,
    ) -> Result<Self, CallActivityRuntimeError> {
        if batch_size == 0 {
            return Err(CallActivityRuntimeError::InvalidConfiguration);
        }
        Ok(Self {
            outbox,
            state,
            workflow_store,
            dispatcher,
            hierarchy: Mutex::new(CallActivityRegistry::default()),
            batch_size,
        })
    }

    /// Cascades a parent lifecycle state (`Cancelled`, `Suspended`, `Active`) to all tracked
    /// non-terminal descendants in the call-activity hierarchy.
    pub fn cascade_parent_state(
        &self,
        parent_instance_id: &str,
        target_state: CallActivityState,
    ) -> Vec<String> {
        self.hierarchy
            .lock()
            .map(|mut reg| reg.cascade_parent_state(parent_instance_id, target_state))
            .unwrap_or_default()
    }

    /// Bubbles a child BPMN error upward through the tracked call-activity hierarchy.
    pub fn propagate_child_error(
        &self,
        child_instance_id: &str,
        error_code: &str,
    ) -> ChildSignalOutcome {
        self.hierarchy.lock().map_or_else(
            |_| ChildSignalOutcome::EscalatedToRoot {
                root_instance_id: child_instance_id.to_owned(),
                code: error_code.to_owned(),
            },
            |mut reg| reg.propagate_child_error(child_instance_id, error_code),
        )
    }

    /// Processes and checkpoints one ordered outbox batch.
    ///
    /// # Errors
    ///
    /// Returns a typed storage, decoding, lineage, dispatch, or checkpoint error.
    pub fn run_once(&self) -> Result<CallActivityRunOutcome, CallActivityRuntimeError> {
        self.run_once_with_batch_size(self.batch_size)
    }

    /// Processes one batch with an explicit batch size.
    ///
    /// # Errors
    ///
    /// Returns a typed configuration, storage, decoding, dispatch, or checkpoint error.
    #[allow(clippy::too_many_lines)]
    pub fn run_once_with_batch_size(
        &self,
        batch_size: usize,
    ) -> Result<CallActivityRunOutcome, CallActivityRuntimeError> {
        if batch_size == 0 {
            return Err(CallActivityRuntimeError::InvalidConfiguration);
        }
        let mut checkpoint = self.state.call_activity_checkpoint()?;
        let records = self.outbox.read_after(checkpoint, batch_size)?;
        if records.len() > batch_size {
            return Err(CallActivityRuntimeError::AdapterBatchLimitExceeded);
        }
        let mut dispatched = 0;
        for record in &records {
            if record.cursor <= checkpoint {
                return Err(CallActivityRuntimeError::NonContiguousOutbox);
            }
            let envelope = EventCodec::decode(&record.payload)
                .map_err(|error| CallActivityRuntimeError::CorruptEvent(error.to_string()))?;
            if envelope.metadata.event_id != record.event_id
                || envelope.metadata.tenant_id.as_str() != record.tenant_id
                || envelope.metadata.instance_id.as_str() != record.instance_id
            {
                return Err(CallActivityRuntimeError::EventScopeMismatch);
            }

            match &envelope.event {
                DomainEvent::ChildWorkflowRequested {
                    node_id,
                    child_instance_id,
                    called_workflow,
                    called_version,
                    input_variables,
                    root_instance_id,
                    ..
                } => {
                    let (command_id, idempotency_key) =
                        deterministic_identity("call-start", &envelope.metadata.event_id)?;
                    let request = ChildWorkflowStartRequest {
                        cursor: record.cursor,
                        source_event_id: envelope.metadata.event_id.clone(),
                        tenant_id: envelope.metadata.tenant_id.clone(),
                        parent_instance_id: envelope.metadata.instance_id.clone(),
                        root_instance_id: root_instance_id
                            .clone()
                            .unwrap_or_else(|| envelope.metadata.instance_id.clone()),
                        parent_call_activity_node_id: node_id.clone(),
                        child_instance_id: child_instance_id.clone(),
                        called_workflow: called_workflow.clone(),
                        called_version: called_version.clone(),
                        input_variables: input_variables.clone(),
                        command_id,
                        idempotency_key,
                        correlation_id: envelope.metadata.correlation_id.clone(),
                        occurred_at_epoch_ms: envelope.metadata.occurred_at_epoch_ms,
                        config_version: envelope.metadata.config_version.clone(),
                        policy_version: envelope.metadata.policy_version.clone(),
                    };
                    self.dispatcher.start_child_workflow(&request)?;
                    if let Ok(mut reg) = self.hierarchy.lock() {
                        reg.register_child(CallActivityLink {
                            child_instance_id: child_instance_id.to_string(),
                            parent_instance_id: envelope.metadata.instance_id.to_string(),
                            parent_node_id: node_id.to_string(),
                            state: CallActivityState::Active,
                            handled_error_codes: Vec::new(),
                            handled_escalation_codes: Vec::new(),
                        });
                    }
                    dispatched += 1;
                }
                DomainEvent::WorkflowCompleted { .. } => {
                    let child_loaded = self
                        .workflow_store
                        .load(&envelope.metadata.tenant_id, &envelope.metadata.instance_id)?;
                    let child_events: Vec<_> = child_loaded
                        .events
                        .into_iter()
                        .map(|event| event.event)
                        .collect();
                    let child_state = rehydrate(
                        child_loaded.snapshot.map(|snapshot| snapshot.state),
                        &child_events,
                    );
                    if let (Some(parent_instance_id), Some(parent_call_activity_node_id)) = (
                        child_state.parent_instance_id,
                        child_state.parent_node_id,
                    ) {
                        let (command_id, idempotency_key) =
                            deterministic_identity("call-complete", &envelope.metadata.event_id)?;
                        let request = ParentCallActivityCompletionRequest {
                            cursor: record.cursor,
                            source_event_id: envelope.metadata.event_id.clone(),
                            tenant_id: envelope.metadata.tenant_id.clone(),
                            parent_instance_id,
                            parent_call_activity_node_id,
                            child_instance_id: envelope.metadata.instance_id.clone(),
                            outputs: child_state.variables,
                            command_id,
                            idempotency_key,
                            correlation_id: envelope.metadata.correlation_id.clone(),
                            occurred_at_epoch_ms: envelope.metadata.occurred_at_epoch_ms,
                            config_version: envelope.metadata.config_version.clone(),
                            policy_version: envelope.metadata.policy_version.clone(),
                        };
                        self.dispatcher.complete_call_activity(&request)?;
                        dispatched += 1;
                    }
                }
                DomainEvent::ChildWorkflowCancelRequested {
                    child_instance_id,
                    reason,
                    ..
                } => {
                    let (command_id, idempotency_key) =
                        deterministic_identity("call-cancel", &envelope.metadata.event_id)?;
                    let request = ChildWorkflowCancelRequest {
                        cursor: record.cursor,
                        source_event_id: envelope.metadata.event_id.clone(),
                        tenant_id: envelope.metadata.tenant_id.clone(),
                        child_instance_id: child_instance_id.clone(),
                        reason: reason.clone(),
                        command_id,
                        idempotency_key,
                        correlation_id: envelope.metadata.correlation_id.clone(),
                        occurred_at_epoch_ms: envelope.metadata.occurred_at_epoch_ms,
                        config_version: envelope.metadata.config_version.clone(),
                        policy_version: envelope.metadata.policy_version.clone(),
                    };
                    self.dispatcher.cancel_child_workflow(&request)?;
                    let _ = self.cascade_parent_state(
                        child_instance_id.as_str(),
                        CallActivityState::Cancelled,
                    );
                    dispatched += 1;
                }
                DomainEvent::WorkflowCancelled { .. } => {
                    let _ = self.cascade_parent_state(
                        envelope.metadata.instance_id.as_str(),
                        CallActivityState::Cancelled,
                    );
                }
                DomainEvent::WorkflowSuspended { .. } => {
                    let _ = self.cascade_parent_state(
                        envelope.metadata.instance_id.as_str(),
                        CallActivityState::Suspended,
                    );
                }
                DomainEvent::WorkflowResumed { .. } => {
                    let _ = self.cascade_parent_state(
                        envelope.metadata.instance_id.as_str(),
                        CallActivityState::Active,
                    );
                }
                DomainEvent::ErrorPropagated { error_code, .. } => {
                    let _ = self.propagate_child_error(
                        envelope.metadata.instance_id.as_str(),
                        error_code,
                    );
                }
                _ => {}
            }

            self.state
                .checkpoint_call_activity(checkpoint, record.cursor)?;
            checkpoint = record.cursor;
        }

        Ok(CallActivityRunOutcome {
            scanned: records.len(),
            dispatched,
            checkpoint,
        })
    }
}

fn deterministic_identity(
    prefix: &str,
    source_event_id: &str,
) -> Result<(CommandId, IdempotencyKey), CallActivityRuntimeError> {
    let raw = format!("{prefix}:{source_event_id}");
    let bounded = if raw.len() <= 128 {
        raw
    } else {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(raw.as_bytes());
        let mut hex = String::with_capacity(prefix.len() + 1 + 64);
        hex.push_str(prefix);
        hex.push(':');
        for byte in digest {
            use std::fmt::Write as _;
            let _ = write!(hex, "{byte:02x}");
        }
        hex
    };
    let command_id =
        CommandId::new(bounded.clone()).map_err(|_| CallActivityRuntimeError::InvalidIdentity)?;
    let idempotency_key =
        IdempotencyKey::new(bounded).map_err(|_| CallActivityRuntimeError::InvalidIdentity)?;
    Ok((command_id, idempotency_key))
}

#[derive(Debug, Error, Clone, Eq, PartialEq)]
pub enum CallActivityRuntimeError {
    #[error("call activity runtime configuration is invalid")]
    InvalidConfiguration,
    #[error("call activity derived command identity is invalid")]
    InvalidIdentity,
    #[error("call activity adapter exceeded its configured batch limit")]
    AdapterBatchLimitExceeded,
    #[error("call activity outbox records are out of order")]
    NonContiguousOutbox,
    #[error("call activity event is corrupt: {0}")]
    CorruptEvent(String),
    #[error("call activity event does not match its outbox scope")]
    EventScopeMismatch,
    #[error("call activity checkpoint compare-and-swap failed")]
    CheckpointConflict,
    #[error("call activity storage failed: {0}")]
    Store(String),
    #[error("call activity dispatch failed: {0}")]
    Dispatch(String),
    #[error(transparent)]
    Outbox(#[from] OutboxError),
    #[error(transparent)]
    WorkflowStore(#[from] StoreError),
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use bpmp_domain_core::{
        ActorId, KeyScope,
    };

    use crate::{
        AuthorizationAudit, CommitOutcome, CommitRequest, CommittedResult, EVENT_SCHEMA_VERSION,
        EventEnvelope, EventMetadata, memory::InMemoryWorkflowStore,
    };

    use super::*;

    #[derive(Default)]
    struct SpyDispatcher {
        starts: Mutex<Vec<ChildWorkflowStartRequest>>,
        completions: Mutex<Vec<ParentCallActivityCompletionRequest>>,
        cancels: Mutex<Vec<ChildWorkflowCancelRequest>>,
    }

    impl CallActivityDispatcherPort for SpyDispatcher {
        fn start_child_workflow(
            &self,
            request: &ChildWorkflowStartRequest,
        ) -> Result<(), CallActivityRuntimeError> {
            self.starts.lock().unwrap().push(request.clone());
            Ok(())
        }

        fn complete_call_activity(
            &self,
            request: &ParentCallActivityCompletionRequest,
        ) -> Result<(), CallActivityRuntimeError> {
            self.completions.lock().unwrap().push(request.clone());
            Ok(())
        }

        fn cancel_child_workflow(
            &self,
            request: &ChildWorkflowCancelRequest,
        ) -> Result<(), CallActivityRuntimeError> {
            self.cancels.lock().unwrap().push(request.clone());
            Ok(())
        }
    }

    fn commit_event(
        store: &InMemoryWorkflowStore,
        instance_id: &str,
        command_id: &str,
        sequence: u64,
        event: DomainEvent,
    ) {
        let tenant = TenantId::new("tenant-a").unwrap();
        let inst = InstanceId::new(instance_id).unwrap();
        let cmd = CommandId::new(command_id).unwrap();
        let corr = CorrelationId::new("corr-1").unwrap();
        let cfg = ConfigVersion::new("cfg-1").unwrap();
        let pol = PolicyVersion::new("pol-1").unwrap();
        let actor = ActorId::new("actor-1").unwrap();
        let scope = KeyScope::new("tenant-a/op").unwrap();
        let wf = WorkflowType::new("wf").unwrap();
        let ver = WorkflowVersion::new("1").unwrap();
        let envelope = EventEnvelope {
            metadata: EventMetadata {
                event_id: format!("{command_id}:{sequence}"),
                tenant_id: tenant.clone(),
                instance_id: inst.clone(),
                sequence,
                schema_version: EVENT_SCHEMA_VERSION,
                correlation_id: corr.clone(),
                causation_command_id: cmd.clone(),
                occurred_at_epoch_ms: 100 + sequence,
                config_version: cfg.clone(),
                policy_version: pol.clone(),
                actor_id: actor.clone(),
                encryption_key_scope: scope.clone(),
                workflow_type: wf.clone(),
                workflow_version: ver.clone(),
                project_id: None,
            },
            event,
        };
        let audit = AuthorizationAudit {
            decision_id: format!("dec-{command_id}"),
            tenant_id: tenant.clone(),
            actor_id: actor.clone(),
            workload_id: "engine".into(),
            roles: vec!["operator".into()],
            action: "TEST".into(),
            workflow_type: wf,
            workflow_version: ver,
            instance_id: inst.clone(),
            active_node_id: "start".into(),
            policy_version: pol.clone(),
            config_version: cfg.clone(),
            bundle_sequence: 1,
            revoke_epoch: 0,
            occurred_at_epoch_ms: 100 + sequence,
            command_id: cmd.clone(),
            correlation_id: corr,
            matched_grant_ids: vec!["grant-1".into()],
            resource_branch_id: None,
            resource_branch_ancestry: Vec::new(),
            organization_version: 0,
            encryption_key_scope: scope,
        };
        let outcome = store
            .commit(CommitRequest {
                tenant_id: tenant,
                instance_id: inst,
                actor_id: actor,
                command_id: cmd,
                idempotency_key: IdempotencyKey::new(format!("idem-{command_id}")).unwrap(),
                expected_version: sequence - 1,
                events: vec![envelope],
                snapshot: None,
                result: CommittedResult {
                    version: sequence,
                    event_ids: vec![format!("{command_id}:{sequence}")],
                    config_version: cfg,
                    policy_version: pol,
                },
                authorization_audit: audit,
            })
            .unwrap();
        assert!(matches!(outcome, CommitOutcome::Committed(_)));
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn coordinator_dispatches_start_completion_and_cancellation_in_outbox_order() {
        let store = Arc::new(InMemoryWorkflowStore::default());
        commit_event(
            &store,
            "parent-1",
            "cmd-1",
            1,
            DomainEvent::WorkflowStarted {
                tenant_id: TenantId::new("tenant-a").unwrap(),
                workflow_type: WorkflowType::new("parent").unwrap(),
                workflow_version: WorkflowVersion::new("1").unwrap(),
                start_node_id: NodeId::new("start").unwrap(),
                initial_variables: BTreeMap::new(),
                resource_branch_id: None,
                resource_branch_ancestry: Vec::new(),
                organization_version: 0,
                parent_instance_id: None,
                parent_node_id: None,
                root_instance_id: None,
                occurred_at_epoch_ms: 101,
            },
        );
        commit_event(
            &store,
            "parent-1",
            "cmd-2",
            2,
            DomainEvent::ChildWorkflowRequested {
                node_id: NodeId::new("call_payment").unwrap(),
                child_instance_id: InstanceId::new("parent-1-call_payment-1").unwrap(),
                called_workflow: WorkflowType::new("payment").unwrap(),
                called_version: Some(WorkflowVersion::new("1").unwrap()),
                input_variables: [("amount".into(), WorkflowValue::Integer(500))].into(),
                root_instance_id: Some(InstanceId::new("parent-1").unwrap()),
                occurred_at_epoch_ms: 102,
            },
        );
        commit_event(
            &store,
            "parent-1-call_payment-1",
            "cmd-3",
            1,
            DomainEvent::WorkflowStarted {
                tenant_id: TenantId::new("tenant-a").unwrap(),
                workflow_type: WorkflowType::new("payment").unwrap(),
                workflow_version: WorkflowVersion::new("1").unwrap(),
                start_node_id: NodeId::new("start").unwrap(),
                initial_variables: [("paid".into(), WorkflowValue::Boolean(true))].into(),
                resource_branch_id: None,
                resource_branch_ancestry: Vec::new(),
                organization_version: 0,
                parent_instance_id: Some(InstanceId::new("parent-1").unwrap()),
                parent_node_id: Some(NodeId::new("call_payment").unwrap()),
                root_instance_id: Some(InstanceId::new("parent-1").unwrap()),
                occurred_at_epoch_ms: 103,
            },
        );
        commit_event(
            &store,
            "parent-1-call_payment-1",
            "cmd-4",
            2,
            DomainEvent::WorkflowCompleted {
                occurred_at_epoch_ms: 104,
            },
        );
        commit_event(
            &store,
            "parent-1",
            "cmd-5",
            3,
            DomainEvent::ChildWorkflowCancelRequested {
                node_id: NodeId::new("call_payment").unwrap(),
                child_instance_id: InstanceId::new("parent-1-call_payment-1").unwrap(),
                reason: "parent-cancelled".into(),
                occurred_at_epoch_ms: 105,
            },
        );

        let dispatcher = Arc::new(SpyDispatcher::default());
        let coordinator = CallActivityCoordinator::new(
            Arc::clone(&store),
            Arc::clone(&store),
            Arc::clone(&store),
            Arc::clone(&dispatcher),
            16,
        )
        .unwrap();

        let outcome = coordinator.run_once().unwrap();
        assert_eq!(outcome.scanned, 5);
        assert_eq!(outcome.dispatched, 3);
        assert_eq!(outcome.checkpoint, 5);

        let starts = dispatcher.starts.lock().unwrap();
        assert_eq!(starts.len(), 1);
        assert_eq!(starts[0].parent_instance_id.as_str(), "parent-1");
        assert_eq!(starts[0].root_instance_id.as_str(), "parent-1");
        assert_eq!(
            starts[0].child_instance_id.as_str(),
            "parent-1-call_payment-1"
        );
        assert_eq!(starts[0].command_id.as_str(), "call-start:cmd-2:2");

        let completions = dispatcher.completions.lock().unwrap();
        assert_eq!(completions.len(), 1);
        assert_eq!(completions[0].parent_instance_id.as_str(), "parent-1");
        assert_eq!(
            completions[0].parent_call_activity_node_id.as_str(),
            "call_payment"
        );
        assert_eq!(
            completions[0].outputs.get("paid"),
            Some(&WorkflowValue::Boolean(true))
        );
        assert_eq!(completions[0].command_id.as_str(), "call-complete:cmd-4:2");

        let cancels = dispatcher.cancels.lock().unwrap();
        assert_eq!(cancels.len(), 1);
        assert_eq!(
            cancels[0].child_instance_id.as_str(),
            "parent-1-call_payment-1"
        );
        assert_eq!(cancels[0].reason, "parent-cancelled");
        assert_eq!(cancels[0].command_id.as_str(), "call-cancel:cmd-5:3");
    }
}
