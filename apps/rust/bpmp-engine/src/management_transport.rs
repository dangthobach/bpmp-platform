use std::sync::Arc;

use bpmp_contracts::engine::v1::engine_management_service_server::{
    EngineManagementService, EngineManagementServiceServer,
};
use bpmp_contracts::engine::v1::{
    EnqueueBoundarySignalRequest, EnqueueBoundarySignalResponse, ManagementSignalKind,
    ReplayDeadLetterRequest, ReplayDeadLetterResponse, RunCompensationRequest,
    RunCompensationResponse,
};
use bpmp_domain_core::{InstanceId, TenantId};
use bpmp_transport_observability::WorkloadAuthorization;
use thiserror::Error;
use tonic::{Request, Response, Status};

use crate::{
    BoundaryPolicyHandle, BoundaryRuntimeError, BoundaryRuntimeStorePort, BoundarySignal,
    BoundarySignalKind, CompensationExecutorPort, CompensationRunOutcome, CompensationRuntime,
    CompensationRuntimeError, CompensationStorePort, DeadLetterReplayError,
    DeadLetterReplayExecutorPort, DeadLetterReplayOutcome, DeadLetterReplayRuntime,
    DeadLetterReplayStorePort, SignalEnqueueOutcome,
};

#[derive(Debug, Error, Clone, Eq, PartialEq)]
pub enum ManagementTransportError {
    #[error("management request field is invalid: {0}")]
    InvalidField(&'static str),
    #[error("management request is denied: {0}")]
    Denied(String),
    #[error("management target was not found: {0}")]
    NotFound(String),
    #[error("management request conflicted: {0}")]
    Conflict(String),
    #[error("management backend is unavailable: {0}")]
    Unavailable(String),
}

impl From<ManagementTransportError> for Status {
    fn from(error: ManagementTransportError) -> Self {
        match error {
            ManagementTransportError::InvalidField(message) => Self::invalid_argument(message),
            ManagementTransportError::Denied(message) => Self::permission_denied(message),
            ManagementTransportError::NotFound(message) => Self::not_found(message),
            ManagementTransportError::Conflict(message) => Self::aborted(message),
            ManagementTransportError::Unavailable(message) => Self::unavailable(message),
        }
    }
}

pub struct GrpcEngineManagementService<B, D, DE, C, CE> {
    boundary_store: Arc<B>,
    boundary_policy: BoundaryPolicyHandle,
    dead_letter_runtime: Arc<DeadLetterReplayRuntime<D, DE>>,
    compensation_runtime: Arc<CompensationRuntime<C, CE>>,
    workload_authorization: Option<WorkloadAuthorization>,
}

impl<B, D, DE, C, CE> Clone for GrpcEngineManagementService<B, D, DE, C, CE> {
    fn clone(&self) -> Self {
        Self {
            boundary_store: Arc::clone(&self.boundary_store),
            boundary_policy: self.boundary_policy.clone(),
            dead_letter_runtime: Arc::clone(&self.dead_letter_runtime),
            compensation_runtime: Arc::clone(&self.compensation_runtime),
            workload_authorization: self.workload_authorization.clone(),
        }
    }
}

impl<B, D, DE, C, CE> GrpcEngineManagementService<B, D, DE, C, CE>
where
    B: BoundaryRuntimeStorePort + 'static,
    D: DeadLetterReplayStorePort + 'static,
    DE: DeadLetterReplayExecutorPort + 'static,
    C: CompensationStorePort + 'static,
    CE: CompensationExecutorPort + 'static,
{
    pub fn new(
        boundary_store: Arc<B>,
        boundary_policy: BoundaryPolicyHandle,
        dead_letter_runtime: Arc<DeadLetterReplayRuntime<D, DE>>,
        compensation_runtime: Arc<CompensationRuntime<C, CE>>,
    ) -> Self {
        Self {
            boundary_store,
            boundary_policy,
            dead_letter_runtime,
            compensation_runtime,
            workload_authorization: None,
        }
    }

    #[must_use]
    pub fn with_workload_authorization(mut self, authorization: WorkloadAuthorization) -> Self {
        self.workload_authorization = Some(authorization);
        self
    }

    pub fn into_server(
        self,
        max_decoding_bytes: usize,
        max_encoding_bytes: usize,
    ) -> EngineManagementServiceServer<Self> {
        EngineManagementServiceServer::new(self)
            .max_decoding_message_size(max_decoding_bytes)
            .max_encoding_message_size(max_encoding_bytes)
    }

    fn authorize<T>(&self, request: &Request<T>, method: &str) -> Result<(), Status> {
        let Some(authorization) = self.workload_authorization.as_ref() else {
            return Ok(());
        };
        if authorization.is_tonic_request_authorized(request, method) {
            Ok(())
        } else {
            Err(Status::permission_denied(
                "caller workload identity is not authorized for engine management",
            ))
        }
    }
}

#[tonic::async_trait]
impl<B, D, DE, C, CE> EngineManagementService for GrpcEngineManagementService<B, D, DE, C, CE>
where
    B: BoundaryRuntimeStorePort + 'static,
    D: DeadLetterReplayStorePort + 'static,
    DE: DeadLetterReplayExecutorPort + 'static,
    C: CompensationStorePort + 'static,
    CE: CompensationExecutorPort + 'static,
{
    async fn enqueue_boundary_signal(
        &self,
        request: Request<EnqueueBoundarySignalRequest>,
    ) -> Result<Response<EnqueueBoundarySignalResponse>, Status> {
        self.authorize(
            &request,
            "/bpmp.engine.v1.EngineManagementService/EnqueueBoundarySignal",
        )?;
        let payload = request.into_inner();
        let store = Arc::clone(&self.boundary_store);
        let policy_handle = self.boundary_policy.clone();
        tokio::task::spawn_blocking(move || {
            let tenant_id = TenantId::new(payload.tenant_id)
                .map_err(|_| ManagementTransportError::InvalidField("tenant_id"))?;
            let instance_id = InstanceId::new(payload.instance_id)
                .map_err(|_| ManagementTransportError::InvalidField("instance_id"))?;
            let kind = match ManagementSignalKind::try_from(payload.kind)
                .map_err(|_| ManagementTransportError::InvalidField("kind"))?
            {
                ManagementSignalKind::Message => BoundarySignalKind::Message,
                ManagementSignalKind::Error => BoundarySignalKind::Error,
                ManagementSignalKind::Unspecified => {
                    return Err(ManagementTransportError::InvalidField("kind"));
                }
            };
            if payload.occurred_at_epoch_ms == 0 {
                return Err(ManagementTransportError::InvalidField(
                    "occurred_at_epoch_ms",
                ));
            }
            let reference = if payload.reference.trim().is_empty() {
                None
            } else {
                Some(payload.reference)
            };
            let authorization_context_ref = if payload.attached_node_id.trim().is_empty() {
                "management-grpc".to_owned()
            } else {
                format!("management-grpc:{}", payload.attached_node_id.trim())
            };
            let signal = BoundarySignal {
                signal_id: payload.signal_id,
                tenant_id,
                instance_id,
                kind,
                reference,
                occurred_at_epoch_ms: payload.occurred_at_epoch_ms,
                authorization_context_ref,
            };
            let policy = policy_handle
                .snapshot()
                .map_err(map_boundary_runtime_error)?;
            signal.validate(&policy).map_err(map_boundary_runtime_error)?;
            let outcome = store
                .enqueue_signal(&signal)
                .map_err(map_boundary_runtime_error)?;
            Ok(EnqueueBoundarySignalResponse {
                duplicate: outcome == SignalEnqueueOutcome::Duplicate,
            })
        })
        .await
        .map_err(|error| Status::internal(format!("management worker failed: {error}")))?
        .map(Response::new)
        .map_err(Status::from)
    }

    async fn replay_dead_letter(
        &self,
        request: Request<ReplayDeadLetterRequest>,
    ) -> Result<Response<ReplayDeadLetterResponse>, Status> {
        self.authorize(
            &request,
            "/bpmp.engine.v1.EngineManagementService/ReplayDeadLetter",
        )?;
        let payload = request.into_inner();
        let runtime = Arc::clone(&self.dead_letter_runtime);
        tokio::task::spawn_blocking(move || {
            let tenant_id = TenantId::new(payload.tenant_id)
                .map_err(|_| ManagementTransportError::InvalidField("tenant_id"))?;
            let outcome = runtime
                .replay(&tenant_id, &payload.dead_letter_id, &payload.replay_id)
                .map_err(map_dead_letter_error)?;
            Ok::<_, ManagementTransportError>(match outcome {
                DeadLetterReplayOutcome::Replayed { node_id } => ReplayDeadLetterResponse {
                    node_id: node_id.to_string(),
                    duplicate: false,
                },
                DeadLetterReplayOutcome::Duplicate { node_id } => ReplayDeadLetterResponse {
                    node_id: node_id.to_string(),
                    duplicate: true,
                },
            })
        })
        .await
        .map_err(|error| Status::internal(format!("management worker failed: {error}")))?
        .map(Response::new)
        .map_err(Status::from)
    }

    async fn run_compensation(
        &self,
        request: Request<RunCompensationRequest>,
    ) -> Result<Response<RunCompensationResponse>, Status> {
        self.authorize(
            &request,
            "/bpmp.engine.v1.EngineManagementService/RunCompensation",
        )?;
        let payload = request.into_inner();
        let runtime = Arc::clone(&self.compensation_runtime);
        tokio::task::spawn_blocking(move || {
            if payload.occurred_at_epoch_ms == 0 {
                return Err(ManagementTransportError::InvalidField(
                    "occurred_at_epoch_ms",
                ));
            }
            let outcome = runtime
                .run_next(
                    &payload.tenant_id,
                    &payload.instance_id,
                    payload.occurred_at_epoch_ms,
                )
                .map_err(map_compensation_error)?;
            Ok(match outcome {
                CompensationRunOutcome::Completed => RunCompensationResponse {
                    executed: false,
                    ledger_entry_id: String::new(),
                    compensation_handler_id: String::new(),
                },
                CompensationRunOutcome::Compensated { ledger_entry_id } => {
                    RunCompensationResponse {
                        executed: true,
                        ledger_entry_id,
                        compensation_handler_id: String::new(),
                    }
                }
            })
        })
        .await
        .map_err(|error| Status::internal(format!("management worker failed: {error}")))?
        .map(Response::new)
        .map_err(Status::from)
    }
}

fn map_boundary_runtime_error(error: BoundaryRuntimeError) -> ManagementTransportError {
    match error {
        BoundaryRuntimeError::InvalidSignalId => ManagementTransportError::InvalidField("signal_id"),
        BoundaryRuntimeError::InvalidSignalReference => {
            ManagementTransportError::InvalidField("reference")
        }
        BoundaryRuntimeError::InvalidAuthorizationContextReference => {
            ManagementTransportError::InvalidField("attached_node_id")
        }
        BoundaryRuntimeError::SignalConflict => {
            ManagementTransportError::Conflict(error.to_string())
        }
        other => ManagementTransportError::Unavailable(other.to_string()),
    }
}

fn map_dead_letter_error(error: DeadLetterReplayError) -> ManagementTransportError {
    match error {
        DeadLetterReplayError::InvalidIdentity => {
            ManagementTransportError::InvalidField("dead_letter_id")
        }
        DeadLetterReplayError::TenantDenied => ManagementTransportError::Denied(error.to_string()),
        DeadLetterReplayError::NotFound => ManagementTransportError::NotFound(error.to_string()),
        DeadLetterReplayError::Store(message) | DeadLetterReplayError::Execution(message) => {
            ManagementTransportError::Unavailable(message)
        }
    }
}

fn map_compensation_error(error: CompensationRuntimeError) -> ManagementTransportError {
    match error {
        CompensationRuntimeError::InvalidScope => {
            ManagementTransportError::InvalidField("tenant_id")
        }
        CompensationRuntimeError::ScopeMismatch => {
            ManagementTransportError::Denied(error.to_string())
        }
        other => ManagementTransportError::Unavailable(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use bpmp_domain_core::{BoundaryRuntimePolicy, NodeId};
    use bpmp_governance_domain::{CompensationLedgerEntry, CompensationStatus};

    use crate::{DeadLetterEntry, memory::InMemoryBoundaryRuntimeStore};

    use super::*;

    struct MemDlStore {
        entry: DeadLetterEntry,
        replays: Mutex<BTreeMap<String, NodeId>>,
    }

    impl DeadLetterReplayStorePort for MemDlStore {
        fn load(&self, id: &str) -> Result<DeadLetterEntry, DeadLetterReplayError> {
            if id == "dl-1" {
                Ok(self.entry.clone())
            } else {
                Err(DeadLetterReplayError::NotFound)
            }
        }
        fn replay_result(
            &self,
            _: &TenantId,
            _: &str,
            replay_id: &str,
        ) -> Result<Option<NodeId>, DeadLetterReplayError> {
            Ok(self.replays.lock().unwrap().get(replay_id).cloned())
        }
        fn commit_replay(
            &self,
            _: &str,
            replay_id: &str,
            node_id: &NodeId,
        ) -> Result<(), DeadLetterReplayError> {
            self.replays
                .lock()
                .unwrap()
                .insert(replay_id.into(), node_id.clone());
            Ok(())
        }
    }

    struct MemDlExec(Mutex<usize>);
    impl DeadLetterReplayExecutorPort for MemDlExec {
        fn replay_node(&self, _: &str, _: &DeadLetterEntry) -> Result<(), DeadLetterReplayError> {
            *self.0.lock().unwrap() += 1;
            Ok(())
        }
    }

    struct MemCompStore(Mutex<Vec<CompensationLedgerEntry>>);
    impl CompensationStorePort for MemCompStore {
        fn pending_entries(
            &self,
            _: &str,
            _: &str,
            limit: usize,
        ) -> Result<Vec<CompensationLedgerEntry>, CompensationRuntimeError> {
            Ok(self.0.lock().unwrap().iter().take(limit).cloned().collect())
        }
        fn mark_compensated(
            &self,
            entry: &CompensationLedgerEntry,
            _: u64,
        ) -> Result<(), CompensationRuntimeError> {
            if let Some(item) = self
                .0
                .lock()
                .unwrap()
                .iter_mut()
                .find(|candidate| candidate.ledger_entry_id == entry.ledger_entry_id)
            {
                item.status = CompensationStatus::Compensated;
            }
            Ok(())
        }
    }

    struct MemCompExec(Mutex<Vec<String>>);
    impl CompensationExecutorPort for MemCompExec {
        fn compensate(
            &self,
            entry: &CompensationLedgerEntry,
        ) -> Result<(), CompensationRuntimeError> {
            self.0.lock().unwrap().push(entry.ledger_entry_id.clone());
            Ok(())
        }
    }

    #[tokio::test]
    async fn management_service_handles_signal_replay_and_compensation() {
        let boundary_store = Arc::new(InMemoryBoundaryRuntimeStore::default());
        let policy = BoundaryPolicyHandle::new(BoundaryRuntimePolicy {
            projection_batch_size: 32,
            dispatch_batch_size: 32,
            max_dispatch_attempts: 3,
            retry_delay_ms: 1_000,
            lease_duration_ms: 30_000,
            max_timer_horizon_ms: 86_400_000,
            max_expression_bytes: 1_024,
            worker_id: "worker-1".into(),
            max_signal_id_bytes: 128,
            max_reference_bytes: 256,
            max_subscriptions_per_instance: 64,
        });
        let dl_store = Arc::new(MemDlStore {
            entry: DeadLetterEntry {
                tenant_id: TenantId::new("tenant-a").unwrap(),
                instance_id: "inst-1".into(),
                failed_node_id: NodeId::new("charge").unwrap(),
                original_event_id: "ev-1".into(),
                payload_reference: "ref-1".into(),
                attempt_count: 3,
            },
            replays: Mutex::new(BTreeMap::new()),
        });
        let dl_exec = Arc::new(MemDlExec(Mutex::new(0)));
        let comp_store = Arc::new(MemCompStore(Mutex::new(vec![CompensationLedgerEntry {
            tenant_id: "tenant-a".into(),
            instance_id: "inst-1".into(),
            saga_ref: "saga-1".into(),
            ledger_entry_id: "entry-1".into(),
            effect_sequence: 1,
            ledger_sequence: 1,
            side_effect_type: "payment".into(),
            target_system: "ledger".into(),
            handler_ref: "refund".into(),
            opaque_operation_ref: "op-1".into(),
            idempotency_key: "comp-1".into(),
            status: CompensationStatus::Pending,
            updated_at_epoch_ms: 10,
        }])));
        let comp_exec = Arc::new(MemCompExec(Mutex::new(Vec::new())));

        let service = GrpcEngineManagementService::new(
            boundary_store,
            policy,
            Arc::new(DeadLetterReplayRuntime::new(dl_store, Arc::clone(&dl_exec))),
            Arc::new(CompensationRuntime::new(comp_store, Arc::clone(&comp_exec), 16).unwrap()),
        );

        let sig_resp = service
            .enqueue_boundary_signal(Request::new(EnqueueBoundarySignalRequest {
                tenant_id: "tenant-a".into(),
                instance_id: "inst-1".into(),
                signal_id: "sig-1".into(),
                kind: ManagementSignalKind::Message.into(),
                reference: "payment-received".into(),
                attached_node_id: "wait_payment".into(),
                occurred_at_epoch_ms: 1_000,
            }))
            .await
            .unwrap()
            .into_inner();
        assert!(!sig_resp.duplicate);

        let sig_dup = service
            .enqueue_boundary_signal(Request::new(EnqueueBoundarySignalRequest {
                tenant_id: "tenant-a".into(),
                instance_id: "inst-1".into(),
                signal_id: "sig-1".into(),
                kind: ManagementSignalKind::Message.into(),
                reference: "payment-received".into(),
                attached_node_id: "wait_payment".into(),
                occurred_at_epoch_ms: 1_000,
            }))
            .await
            .unwrap()
            .into_inner();
        assert!(sig_dup.duplicate);

        let replay_resp = service
            .replay_dead_letter(Request::new(ReplayDeadLetterRequest {
                tenant_id: "tenant-a".into(),
                dead_letter_id: "dl-1".into(),
                replay_id: "replay-1".into(),
            }))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(replay_resp.node_id, "charge");
        assert!(!replay_resp.duplicate);
        assert_eq!(*dl_exec.0.lock().unwrap(), 1);

        let comp_resp = service
            .run_compensation(Request::new(RunCompensationRequest {
                tenant_id: "tenant-a".into(),
                instance_id: "inst-1".into(),
                occurred_at_epoch_ms: 2_000,
            }))
            .await
            .unwrap()
            .into_inner();
        assert!(comp_resp.executed);
        assert_eq!(comp_resp.ledger_entry_id, "entry-1");
        assert_eq!(comp_exec.0.lock().unwrap().as_slice(), ["entry-1"]);
    }
}
