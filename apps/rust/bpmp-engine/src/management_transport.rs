use std::collections::BTreeMap;
use std::sync::Arc;

use bpmp_contracts::engine::v1::engine_management_service_server::{
    EngineManagementService, EngineManagementServiceServer,
};
use bpmp_contracts::engine::v1::{
    ActiveTimerView, ActivityMigrationMapping as WireActivityMigrationMapping,
    BatchOperationItemReceipt as WireBatchOperationItemReceipt,
    BatchOperationKind as WireBatchOperationKind,
    BatchOperationStatus as WireBatchOperationStatus, BatchOperationView, BroadcastSignalRequest,
    BroadcastSignalResponse, CancelBatchOperationRequest, CancelBatchOperationResponse,
    CreateBatchOperationRequest, CreateBatchOperationResponse, EnqueueBoundarySignalRequest,
    EnqueueBoundarySignalResponse, GetBatchOperationRequest, GetBatchOperationResponse,
    ListActiveTimersRequest, ListActiveTimersResponse, ListBatchOperationsRequest,
    ListBatchOperationsResponse, ManagementSignalKind, MigrateProcessInstanceRequest,
    MigrateProcessInstanceResponse, MigrationValidationIssue as WireMigrationValidationIssue,
    ReplayDeadLetterRequest, ReplayDeadLetterResponse, RescheduleTimerRequest,
    RescheduleTimerResponse, RunCompensationRequest, RunCompensationResponse,
    RunLifecycleMaintenanceRequest, RunLifecycleMaintenanceResponse,
    ValidateProcessMigrationRequest, ValidateProcessMigrationResponse,
};
use bpmp_domain_core::{
    Command, CommandId, CorrelationId, IdempotencyKey, InstanceId, MigrationValidationReport,
    NodeId, ProcessMigrationPlan, ProjectId, TenantId, WorkflowType, WorkflowVersion, rehydrate,
};
use bpmp_transport_observability::WorkloadAuthorization;
use thiserror::Error;
use tonic::{Request, Response, Status};

use crate::transport::map_workflow_variables;
use crate::{
    ActorProofKind, AuthorizationProviderPort, AuthorizedCommand, BatchOperationError,
    BatchOperationKind, BatchOperationRecord, BatchOperationStatus, BatchOperationStorePort,
    BoundaryDispatchCredentialsPort, BoundaryDispatchRequest, BoundaryDispatchSource,
    BoundaryPolicyHandle, BoundaryRuntimeError, BoundaryRuntimeStorePort, BoundarySignal,
    BoundarySignalKind, BoundarySubscriptionKey, BranchScopeResolverPort,
    CommandDefinitionProviderPort, CompensationExecutorPort, CompensationRunOutcome,
    CompensationRuntime, CompensationRuntimeError, CompensationStorePort,
    ConfigurationProviderPort, DeadLetterReplayError, DeadLetterReplayExecutorPort,
    DeadLetterReplayOutcome, DeadLetterReplayRuntime, DeadLetterReplayStorePort, Engine,
    HandleOutcome, LifecycleMaintenancePolicy, LifecycleMaintenancePort,
    ProcessMigrationExecutionInput, ProcessMigrationExecutionOutcome, ProcessMigrationServicePort,
    ProcessMigrationValidationInput, SignalEnqueueOutcome, WorkflowStorePort,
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
    migration_service: Option<Arc<dyn ProcessMigrationServicePort>>,
    lifecycle_maintenance: Option<Arc<dyn LifecycleMaintenancePort>>,
    batch_store: Option<Arc<dyn BatchOperationStorePort>>,
}

impl<B, D, DE, C, CE> Clone for GrpcEngineManagementService<B, D, DE, C, CE> {
    fn clone(&self) -> Self {
        Self {
            boundary_store: Arc::clone(&self.boundary_store),
            boundary_policy: self.boundary_policy.clone(),
            dead_letter_runtime: Arc::clone(&self.dead_letter_runtime),
            compensation_runtime: Arc::clone(&self.compensation_runtime),
            workload_authorization: self.workload_authorization.clone(),
            migration_service: self.migration_service.clone(),
            lifecycle_maintenance: self.lifecycle_maintenance.clone(),
            batch_store: self.batch_store.clone(),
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
            migration_service: None,
            lifecycle_maintenance: None,
            batch_store: None,
        }
    }

    #[must_use]
    pub fn with_workload_authorization(mut self, authorization: WorkloadAuthorization) -> Self {
        self.workload_authorization = Some(authorization);
        self
    }

    #[must_use]
    pub fn with_migration_service(
        mut self,
        migration_service: Arc<dyn ProcessMigrationServicePort>,
    ) -> Self {
        self.migration_service = Some(migration_service);
        self
    }

    #[must_use]
    pub fn with_lifecycle_maintenance(
        mut self,
        lifecycle_maintenance: Arc<dyn LifecycleMaintenancePort>,
    ) -> Self {
        self.lifecycle_maintenance = Some(lifecycle_maintenance);
        self
    }

    #[must_use]
    pub fn with_batch_store(mut self, batch_store: Arc<dyn BatchOperationStorePort>) -> Self {
        self.batch_store = Some(batch_store);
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
                ManagementSignalKind::Signal => BoundarySignalKind::Signal,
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

    async fn broadcast_signal(
        &self,
        request: Request<BroadcastSignalRequest>,
    ) -> Result<Response<BroadcastSignalResponse>, Status> {
        self.authorize(
            &request,
            "/bpmp.engine.v1.EngineManagementService/BroadcastSignal",
        )?;
        let payload = request.into_inner();
        let store = Arc::clone(&self.boundary_store);
        let policy_handle = self.boundary_policy.clone();
        tokio::task::spawn_blocking(move || {
            let tenant_id = TenantId::new(payload.tenant_id)
                .map_err(|_| ManagementTransportError::InvalidField("tenant_id"))?;
            if payload.signal_id.trim().is_empty() {
                return Err(ManagementTransportError::InvalidField("signal_id"));
            }
            if payload.signal_ref.trim().is_empty() {
                return Err(ManagementTransportError::InvalidField("signal_ref"));
            }
            if payload.occurred_at_epoch_ms == 0 {
                return Err(ManagementTransportError::InvalidField(
                    "occurred_at_epoch_ms",
                ));
            }
            let policy = policy_handle
                .snapshot()
                .map_err(map_boundary_runtime_error)?;
            let (matched_instances, enqueued_signals) = store
                .broadcast_signal(
                    &tenant_id,
                    &payload.signal_id,
                    &payload.signal_ref,
                    None,
                    payload.occurred_at_epoch_ms,
                    "management-grpc-broadcast",
                    policy.max_signal_broadcast_targets as usize,
                )
                .map_err(map_boundary_runtime_error)?;
            Ok(BroadcastSignalResponse {
                matched_instances,
                enqueued_signals,
            })
        })
        .await
        .map_err(|error| Status::internal(format!("management worker failed: {error}")))?
        .map(Response::new)
        .map_err(Status::from)
    }

    async fn reschedule_timer(
        &self,
        request: Request<RescheduleTimerRequest>,
    ) -> Result<Response<RescheduleTimerResponse>, Status> {
        self.authorize(
            &request,
            "/bpmp.engine.v1.EngineManagementService/RescheduleTimer",
        )?;
        let payload = request.into_inner();
        let store = Arc::clone(&self.boundary_store);
        tokio::task::spawn_blocking(move || {
            let tenant_id = TenantId::new(payload.tenant_id)
                .map_err(|_| ManagementTransportError::InvalidField("tenant_id"))?;
            let instance_id = InstanceId::new(payload.instance_id)
                .map_err(|_| ManagementTransportError::InvalidField("instance_id"))?;
            let boundary_event_id = NodeId::new(payload.boundary_event_id)
                .map_err(|_| ManagementTransportError::InvalidField("boundary_event_id"))?;
            if payload.new_due_at_epoch_ms == 0 {
                return Err(ManagementTransportError::InvalidField(
                    "new_due_at_epoch_ms",
                ));
            }
            let key = BoundarySubscriptionKey {
                tenant_id,
                instance_id,
                boundary_event_id,
            };
            let previous_due_at_epoch_ms = store
                .reschedule_timer(&key, payload.new_due_at_epoch_ms)
                .map_err(map_boundary_runtime_error)?;
            Ok(RescheduleTimerResponse {
                previous_due_at_epoch_ms,
                new_due_at_epoch_ms: payload.new_due_at_epoch_ms,
            })
        })
        .await
        .map_err(|error| Status::internal(format!("management worker failed: {error}")))?
        .map(Response::new)
        .map_err(Status::from)
    }

    async fn list_active_timers(
        &self,
        request: Request<ListActiveTimersRequest>,
    ) -> Result<Response<ListActiveTimersResponse>, Status> {
        self.authorize(
            &request,
            "/bpmp.engine.v1.EngineManagementService/ListActiveTimers",
        )?;
        let payload = request.into_inner();
        let store = Arc::clone(&self.boundary_store);
        tokio::task::spawn_blocking(move || {
            let tenant_id = TenantId::new(payload.tenant_id)
                .map_err(|_| ManagementTransportError::InvalidField("tenant_id"))?;
            let instance_id = if payload.instance_id.trim().is_empty() {
                None
            } else {
                Some(
                    InstanceId::new(payload.instance_id)
                        .map_err(|_| ManagementTransportError::InvalidField("instance_id"))?,
                )
            };
            let limit = if payload.limit == 0 {
                100
            } else {
                (payload.limit as usize).min(1_000)
            };
            let timers = store
                .list_active_timers(&tenant_id, instance_id.as_ref(), limit)
                .map_err(map_boundary_runtime_error)?
                .into_iter()
                .map(|timer| ActiveTimerView {
                    tenant_id: timer.tenant_id.to_string(),
                    instance_id: timer.instance_id.to_string(),
                    boundary_event_id: timer.boundary_event_id.to_string(),
                    attached_node_id: timer.attached_node_id.to_string(),
                    due_at_epoch_ms: timer.due_at_epoch_ms,
                    attempts: timer.attempts,
                    dead_lettered: timer.dead_lettered,
                })
                .collect();
            Ok::<_, ManagementTransportError>(ListActiveTimersResponse { timers })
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

    async fn validate_process_migration(
        &self,
        request: Request<ValidateProcessMigrationRequest>,
    ) -> Result<Response<ValidateProcessMigrationResponse>, Status> {
        self.authorize(
            &request,
            "/bpmp.engine.v1.EngineManagementService/ValidateProcessMigration",
        )?;
        let Some(service) = self.migration_service.as_ref().map(Arc::clone) else {
            return Err(Status::unimplemented(
                "process migration service is not configured on this node",
            ));
        };
        let payload = request.into_inner();
        tokio::task::spawn_blocking(move || {
            let tenant_id = TenantId::new(payload.tenant_id)
                .map_err(|_| ManagementTransportError::InvalidField("tenant_id"))?;
            let instance_id = InstanceId::new(payload.instance_id)
                .map_err(|_| ManagementTransportError::InvalidField("instance_id"))?;
            let workflow_type = WorkflowType::new(payload.workflow_type)
                .map_err(|_| ManagementTransportError::InvalidField("workflow_type"))?;
            let source_workflow_version = WorkflowVersion::new(payload.source_workflow_version)
                .map_err(|_| ManagementTransportError::InvalidField("source_workflow_version"))?;
            let target_workflow_version = WorkflowVersion::new(payload.target_workflow_version)
                .map_err(|_| ManagementTransportError::InvalidField("target_workflow_version"))?;
            let activity_mappings = parse_activity_mappings(&payload.activity_mappings)?;
            let report = service
                .validate_migration(&ProcessMigrationValidationInput {
                    tenant_id,
                    instance_id,
                    workflow_type,
                    source_workflow_version,
                    plan: ProcessMigrationPlan {
                        target_workflow_version,
                        activity_mappings,
                        additional_variables: BTreeMap::new(),
                        update_boundary_subscriptions: payload.update_boundary_subscriptions,
                    },
                })
                .map_err(ManagementTransportError::Unavailable)?;
            Ok::<_, ManagementTransportError>(ValidateProcessMigrationResponse {
                valid: report.valid,
                issues: report
                    .issues
                    .into_iter()
                    .map(|issue| WireMigrationValidationIssue {
                        code: issue.code,
                        node_id: issue.node_id.map_or_else(String::new, |id| id.to_string()),
                        detail: issue.detail,
                    })
                    .collect(),
                resolved_mappings: report
                    .resolved_mappings
                    .into_iter()
                    .map(|(from, to)| WireActivityMigrationMapping {
                        from_node_id: from.to_string(),
                        to_node_id: to.to_string(),
                    })
                    .collect(),
            })
        })
        .await
        .map_err(|error| Status::internal(format!("management worker failed: {error}")))?
        .map(Response::new)
        .map_err(Status::from)
    }

    async fn migrate_process_instance(
        &self,
        request: Request<MigrateProcessInstanceRequest>,
    ) -> Result<Response<MigrateProcessInstanceResponse>, Status> {
        self.authorize(
            &request,
            "/bpmp.engine.v1.EngineManagementService/MigrateProcessInstance",
        )?;
        let Some(service) = self.migration_service.as_ref().map(Arc::clone) else {
            return Err(Status::unimplemented(
                "process migration service is not configured on this node",
            ));
        };
        let payload = request.into_inner();
        tokio::task::spawn_blocking(move || {
            if payload.occurred_at_epoch_ms == 0 {
                return Err(ManagementTransportError::InvalidField(
                    "occurred_at_epoch_ms",
                ));
            }
            let tenant_id = TenantId::new(payload.tenant_id)
                .map_err(|_| ManagementTransportError::InvalidField("tenant_id"))?;
            let instance_id = InstanceId::new(payload.instance_id)
                .map_err(|_| ManagementTransportError::InvalidField("instance_id"))?;
            let workflow_type = WorkflowType::new(payload.workflow_type)
                .map_err(|_| ManagementTransportError::InvalidField("workflow_type"))?;
            let source_workflow_version = WorkflowVersion::new(payload.source_workflow_version)
                .map_err(|_| ManagementTransportError::InvalidField("source_workflow_version"))?;
            let target_workflow_version = WorkflowVersion::new(payload.target_workflow_version)
                .map_err(|_| ManagementTransportError::InvalidField("target_workflow_version"))?;
            let command_id = CommandId::new(payload.command_id)
                .map_err(|_| ManagementTransportError::InvalidField("command_id"))?;
            let idempotency_key = IdempotencyKey::new(payload.idempotency_key)
                .map_err(|_| ManagementTransportError::InvalidField("idempotency_key"))?;
            let activity_mappings = parse_activity_mappings(&payload.activity_mappings)?;
            let additional_variables = map_workflow_variables(&payload.additional_variables)
                .map_err(|_| ManagementTransportError::InvalidField("additional_variables"))?;
            let outcome = service
                .migrate_instance(&ProcessMigrationExecutionInput {
                    tenant_id,
                    instance_id,
                    workflow_type,
                    source_workflow_version,
                    plan: ProcessMigrationPlan {
                        target_workflow_version,
                        activity_mappings,
                        additional_variables,
                        update_boundary_subscriptions: payload.update_boundary_subscriptions,
                    },
                    command_id,
                    idempotency_key,
                    occurred_at_epoch_ms: payload.occurred_at_epoch_ms,
                })
                .map_err(ManagementTransportError::Conflict)?;
            Ok::<_, ManagementTransportError>(MigrateProcessInstanceResponse {
                migrated: outcome.migrated,
                committed_sequence: outcome.committed_sequence,
                target_workflow_version: outcome.target_workflow_version.to_string(),
            })
        })
        .await
        .map_err(|error| Status::internal(format!("management worker failed: {error}")))?
        .map(Response::new)
        .map_err(Status::from)
    }

    async fn run_lifecycle_maintenance(
        &self,
        request: Request<RunLifecycleMaintenanceRequest>,
    ) -> Result<Response<RunLifecycleMaintenanceResponse>, Status> {
        self.authorize(
            &request,
            "/bpmp.engine.v1.EngineManagementService/RunLifecycleMaintenance",
        )?;
        let Some(maintenance) = self.lifecycle_maintenance.as_ref().map(Arc::clone) else {
            return Err(Status::unimplemented(
                "lifecycle maintenance is not configured on this node",
            ));
        };
        let payload = request.into_inner();
        tokio::task::spawn_blocking(move || {
            if payload.now_epoch_ms == 0 {
                return Err(ManagementTransportError::InvalidField("now_epoch_ms"));
            }
            let policy = LifecycleMaintenancePolicy {
                now_epoch_ms: payload.now_epoch_ms,
                prune_pre_snapshot_events: payload.prune_pre_snapshot_events,
                keep_tail_events_before_snapshot: payload.keep_tail_events_before_snapshot,
                completed_instance_ttl_ms: payload.completed_instance_ttl_ms,
                outbox_retain_tail_records: payload.outbox_retain_tail_records,
                idempotency_ttl_ms: payload.idempotency_ttl_ms,
                dedup_ttl_ms: payload.dedup_ttl_ms,
                boundary_signal_ttl_ms: payload.boundary_signal_ttl_ms,
                max_records_per_run: if payload.max_records_per_run == 0 {
                    5_000
                } else {
                    payload.max_records_per_run
                },
                compact_after_prune: payload.compact_after_prune,
            };
            let report = maintenance
                .run_lifecycle_maintenance(&policy)
                .map_err(|error| ManagementTransportError::Unavailable(error.to_string()))?;
            Ok::<_, ManagementTransportError>(RunLifecycleMaintenanceResponse {
                pruned_pre_snapshot_events: report.pruned_pre_snapshot_events,
                archived_completed_instances: report.archived_completed_instances,
                pruned_completed_events: report.pruned_completed_events,
                pruned_completed_snapshots: report.pruned_completed_snapshots,
                pruned_outbox_records: report.pruned_outbox_records,
                pruned_idempotency_records: report.pruned_idempotency_records,
                pruned_dedup_records: report.pruned_dedup_records,
                pruned_boundary_signals: report.pruned_boundary_signals,
                compacted_column_families: report.compacted_column_families,
            })
        })
        .await
        .map_err(|error| Status::internal(format!("management worker failed: {error}")))?
        .map(Response::new)
        .map_err(Status::from)
    }

    async fn create_batch_operation(
        &self,
        request: Request<CreateBatchOperationRequest>,
    ) -> Result<Response<CreateBatchOperationResponse>, Status> {
        self.authorize(
            &request,
            "/bpmp.engine.v1.EngineManagementService/CreateBatchOperation",
        )?;
        let Some(store) = self.batch_store.as_ref().map(Arc::clone) else {
            return Err(Status::unimplemented("batch operations store is not configured"));
        };
        let payload = request.into_inner();
        tokio::task::spawn_blocking(move || {
            let tenant_id = TenantId::new(payload.tenant_id)
                .map_err(|_| ManagementTransportError::InvalidField("tenant_id"))?;
            let project_id = ProjectId::new(payload.project_id)
                .map_err(|_| ManagementTransportError::InvalidField("project_id"))?;
            if payload.batch_id.trim().is_empty() {
                return Err(ManagementTransportError::InvalidField("batch_id"));
            }
            let kind = match WireBatchOperationKind::try_from(payload.kind) {
                Ok(WireBatchOperationKind::MigrateInstances) => BatchOperationKind::MigrateInstances,
                Ok(WireBatchOperationKind::CancelInstances) => BatchOperationKind::CancelInstances,
                Ok(WireBatchOperationKind::SuspendInstances) => BatchOperationKind::SuspendInstances,
                Ok(WireBatchOperationKind::ResumeInstances) => BatchOperationKind::ResumeInstances,
                Ok(WireBatchOperationKind::BroadcastSignal) => BatchOperationKind::BroadcastSignal,
                _ => return Err(ManagementTransportError::InvalidField("kind")),
            };
            let instance_ids: Vec<InstanceId> = payload
                .instance_ids
                .into_iter()
                .map(|raw| {
                    InstanceId::new(raw)
                        .map_err(|_| ManagementTransportError::InvalidField("instance_ids"))
                })
                .collect::<Result<_, _>>()?;
            if instance_ids.is_empty() {
                return Err(ManagementTransportError::InvalidField("instance_ids"));
            }
            let mut activity_mappings = BTreeMap::new();
            for m in payload.activity_mappings {
                activity_mappings.insert(m.from_node_id, m.to_node_id);
            }
            let record = BatchOperationRecord {
                batch_id: payload.batch_id,
                tenant_id,
                project_id,
                kind,
                status: BatchOperationStatus::Pending,
                instance_ids,
                workflow_type: (!payload.workflow_type.trim().is_empty())
                    .then_some(payload.workflow_type),
                target_workflow_version: (!payload.target_workflow_version.trim().is_empty())
                    .then_some(payload.target_workflow_version),
                activity_mappings,
                signal_ref: (!payload.signal_ref.trim().is_empty()).then_some(payload.signal_ref),
                reason: (!payload.reason.trim().is_empty()).then_some(payload.reason),
                processed_items: 0,
                succeeded_items: 0,
                failed_items: 0,
                created_at_epoch_ms: payload.occurred_at_epoch_ms,
                updated_at_epoch_ms: payload.occurred_at_epoch_ms,
                receipts: Vec::new(),
            };
            let (saved, duplicate) = store
                .create_batch(record)
                .map_err(map_batch_error)?;
            Ok::<_, ManagementTransportError>(CreateBatchOperationResponse {
                batch: Some(batch_to_wire(&saved)),
                duplicate,
            })
        })
        .await
        .map_err(|error| Status::internal(format!("management worker failed: {error}")))?
        .map(Response::new)
        .map_err(Status::from)
    }

    async fn get_batch_operation(
        &self,
        request: Request<GetBatchOperationRequest>,
    ) -> Result<Response<GetBatchOperationResponse>, Status> {
        self.authorize(
            &request,
            "/bpmp.engine.v1.EngineManagementService/GetBatchOperation",
        )?;
        let Some(store) = self.batch_store.as_ref().map(Arc::clone) else {
            return Err(Status::unimplemented("batch operations store is not configured"));
        };
        let payload = request.into_inner();
        tokio::task::spawn_blocking(move || {
            let tenant_id = TenantId::new(payload.tenant_id)
                .map_err(|_| ManagementTransportError::InvalidField("tenant_id"))?;
            let project_id = ProjectId::new(payload.project_id)
                .map_err(|_| ManagementTransportError::InvalidField("project_id"))?;
            let batch = store
                .get_batch(&tenant_id, &project_id, &payload.batch_id)
                .map_err(map_batch_error)?;
            Ok::<_, ManagementTransportError>(GetBatchOperationResponse {
                batch: Some(batch_to_wire(&batch)),
            })
        })
        .await
        .map_err(|error| Status::internal(format!("management worker failed: {error}")))?
        .map(Response::new)
        .map_err(Status::from)
    }

    async fn list_batch_operations(
        &self,
        request: Request<ListBatchOperationsRequest>,
    ) -> Result<Response<ListBatchOperationsResponse>, Status> {
        self.authorize(
            &request,
            "/bpmp.engine.v1.EngineManagementService/ListBatchOperations",
        )?;
        let Some(store) = self.batch_store.as_ref().map(Arc::clone) else {
            return Err(Status::unimplemented("batch operations store is not configured"));
        };
        let payload = request.into_inner();
        tokio::task::spawn_blocking(move || {
            let tenant_id = TenantId::new(payload.tenant_id)
                .map_err(|_| ManagementTransportError::InvalidField("tenant_id"))?;
            let project_id = ProjectId::new(payload.project_id)
                .map_err(|_| ManagementTransportError::InvalidField("project_id"))?;
            let limit = if payload.limit == 0 {
                50
            } else {
                payload.limit as usize
            };
            let batches = store
                .list_batches(&tenant_id, &project_id, limit)
                .map_err(map_batch_error)?;
            Ok::<_, ManagementTransportError>(ListBatchOperationsResponse {
                batches: batches.iter().map(batch_to_wire).collect(),
            })
        })
        .await
        .map_err(|error| Status::internal(format!("management worker failed: {error}")))?
        .map(Response::new)
        .map_err(Status::from)
    }

    async fn cancel_batch_operation(
        &self,
        request: Request<CancelBatchOperationRequest>,
    ) -> Result<Response<CancelBatchOperationResponse>, Status> {
        self.authorize(
            &request,
            "/bpmp.engine.v1.EngineManagementService/CancelBatchOperation",
        )?;
        let Some(store) = self.batch_store.as_ref().map(Arc::clone) else {
            return Err(Status::unimplemented("batch operations store is not configured"));
        };
        let payload = request.into_inner();
        tokio::task::spawn_blocking(move || {
            let tenant_id = TenantId::new(payload.tenant_id)
                .map_err(|_| ManagementTransportError::InvalidField("tenant_id"))?;
            let project_id = ProjectId::new(payload.project_id)
                .map_err(|_| ManagementTransportError::InvalidField("project_id"))?;
            let mut batch = store
                .get_batch(&tenant_id, &project_id, &payload.batch_id)
                .map_err(map_batch_error)?;
            if matches!(
                batch.status,
                BatchOperationStatus::Completed | BatchOperationStatus::PartiallyFailed
            ) {
                return Err(ManagementTransportError::Conflict(
                    "batch operation is already terminal".into(),
                ));
            }
            batch.status = BatchOperationStatus::Cancelled;
            batch.updated_at_epoch_ms = payload.occurred_at_epoch_ms;
            store.save_batch(batch.clone()).map_err(map_batch_error)?;
            Ok::<_, ManagementTransportError>(CancelBatchOperationResponse {
                batch: Some(batch_to_wire(&batch)),
            })
        })
        .await
        .map_err(|error| Status::internal(format!("management worker failed: {error}")))?
        .map(Response::new)
        .map_err(Status::from)
    }
}

fn map_batch_error(error: BatchOperationError) -> ManagementTransportError {
    match error {
        BatchOperationError::InvalidField(f) => ManagementTransportError::InvalidField(f),
        BatchOperationError::NotFound(m) => ManagementTransportError::NotFound(m),
        BatchOperationError::InvalidState(m) => ManagementTransportError::Conflict(m),
        BatchOperationError::Storage(m) => ManagementTransportError::Unavailable(m),
    }
}

fn batch_to_wire(batch: &BatchOperationRecord) -> BatchOperationView {
    BatchOperationView {
        batch_id: batch.batch_id.clone(),
        tenant_id: batch.tenant_id.to_string(),
        project_id: batch.project_id.to_string(),
        kind: match batch.kind {
            BatchOperationKind::MigrateInstances => WireBatchOperationKind::MigrateInstances as i32,
            BatchOperationKind::CancelInstances => WireBatchOperationKind::CancelInstances as i32,
            BatchOperationKind::SuspendInstances => WireBatchOperationKind::SuspendInstances as i32,
            BatchOperationKind::ResumeInstances => WireBatchOperationKind::ResumeInstances as i32,
            BatchOperationKind::BroadcastSignal => WireBatchOperationKind::BroadcastSignal as i32,
        },
        status: match batch.status {
            BatchOperationStatus::Pending => WireBatchOperationStatus::Pending as i32,
            BatchOperationStatus::Running => WireBatchOperationStatus::Running as i32,
            BatchOperationStatus::Completed => WireBatchOperationStatus::Completed as i32,
            BatchOperationStatus::PartiallyFailed => {
                WireBatchOperationStatus::PartiallyFailed as i32
            }
            BatchOperationStatus::Cancelled => WireBatchOperationStatus::Cancelled as i32,
        },
        total_items: batch.total_items(),
        processed_items: batch.processed_items,
        succeeded_items: batch.succeeded_items,
        failed_items: batch.failed_items,
        created_at_epoch_ms: batch.created_at_epoch_ms,
        updated_at_epoch_ms: batch.updated_at_epoch_ms,
        receipts: batch
            .receipts
            .iter()
            .map(|r| WireBatchOperationItemReceipt {
                instance_id: r.instance_id.to_string(),
                succeeded: r.succeeded,
                error_message: r.error_message.clone().unwrap_or_default(),
            })
            .collect(),
    }
}

fn parse_activity_mappings(
    mappings: &[WireActivityMigrationMapping],
) -> Result<BTreeMap<NodeId, NodeId>, ManagementTransportError> {
    let mut parsed = BTreeMap::new();
    for mapping in mappings {
        let from_node_id = NodeId::new(mapping.from_node_id.clone())
            .map_err(|_| ManagementTransportError::InvalidField("from_node_id"))?;
        let to_node_id = NodeId::new(mapping.to_node_id.clone())
            .map_err(|_| ManagementTransportError::InvalidField("to_node_id"))?;
        if parsed.insert(from_node_id, to_node_id).is_some() {
            return Err(ManagementTransportError::InvalidField("activity_mappings"));
        }
    }
    Ok(parsed)
}

/// Engine-backed adapter implementing [`ProcessMigrationServicePort`] for the management plane.
pub struct EngineProcessMigrationService<C, S, A, D, P> {
    engine: Engine<C, S, A>,
    definitions: D,
    credentials: P,
    branch_scope_resolver: Option<Arc<dyn BranchScopeResolverPort>>,
}

impl<C, S, A, D, P> EngineProcessMigrationService<C, S, A, D, P> {
    pub const fn new(engine: Engine<C, S, A>, definitions: D, credentials: P) -> Self {
        Self {
            engine,
            definitions,
            credentials,
            branch_scope_resolver: None,
        }
    }

    #[must_use]
    pub fn with_branch_scope_resolver(
        mut self,
        resolver: Option<Arc<dyn BranchScopeResolverPort>>,
    ) -> Self {
        self.branch_scope_resolver = resolver;
        self
    }
}

impl<C, S, A, D, P> ProcessMigrationServicePort for EngineProcessMigrationService<C, S, A, D, P>
where
    C: ConfigurationProviderPort,
    S: WorkflowStorePort,
    A: AuthorizationProviderPort,
    D: CommandDefinitionProviderPort,
    P: BoundaryDispatchCredentialsPort,
{
    fn validate_migration(
        &self,
        input: &ProcessMigrationValidationInput,
    ) -> Result<MigrationValidationReport, String> {
        let source = self.definitions.resolve(
            &input.tenant_id,
            &input.workflow_type,
            &input.source_workflow_version,
        )?;
        let target = self.definitions.resolve(
            &input.tenant_id,
            &input.workflow_type,
            &input.plan.target_workflow_version,
        )?;
        self.engine
            .validate_migration(
                &source,
                &target,
                &input.tenant_id,
                &input.instance_id,
                &input.plan,
            )
            .map_err(|error| error.to_string())
    }

    fn migrate_instance(
        &self,
        input: &ProcessMigrationExecutionInput,
    ) -> Result<ProcessMigrationExecutionOutcome, String> {
        let source = self.definitions.resolve(
            &input.tenant_id,
            &input.workflow_type,
            &input.source_workflow_version,
        )?;
        let target = self.definitions.resolve(
            &input.tenant_id,
            &input.workflow_type,
            &input.plan.target_workflow_version,
        )?;
        let correlation_id =
            CorrelationId::new(format!("migrate:{}", input.command_id)).map_err(|e| e.to_string())?;
        let dispatch_request = BoundaryDispatchRequest {
            tenant_id: input.tenant_id.clone(),
            instance_id: input.instance_id.clone(),
            command_id: input.command_id.clone(),
            idempotency_key: input.idempotency_key.clone(),
            correlation_id: correlation_id.clone(),
            command: Command::MigrateProcessInstance {
                plan: input.plan.clone(),
                occurred_at_epoch_ms: input.occurred_at_epoch_ms,
            },
            source: BoundaryDispatchSource::ExternalWorker,
            occurred_at_epoch_ms: input.occurred_at_epoch_ms,
            workflow_type: input.workflow_type.clone(),
            workflow_version: input.plan.target_workflow_version.clone(),
            authorization_context_ref: Some("management-grpc-migration".into()),
        };
        let credentials = self
            .credentials
            .resolve(&dispatch_request)
            .map_err(|error| error.to_string())?;
        let loaded = self
            .engine
            .store()
            .load(&input.tenant_id, &input.instance_id)
            .map_err(|error| error.to_string())?;
        let history: Vec<_> = loaded.events.iter().map(|e| e.event.clone()).collect();
        let state = rehydrate(
            loaded.snapshot.as_ref().map(|s| s.state.clone()),
            &history,
        );
        let resolved_branch_scope = match state.resource_branch_id {
            Some(branch_id) => Some(
                self.branch_scope_resolver
                    .as_ref()
                    .ok_or_else(|| "branch scope resolver is unavailable".to_owned())?
                    .resolve(
                        &input.tenant_id,
                        &branch_id,
                        &input.command_id,
                        &credentials.workload_proof,
                    )?,
            ),
            None => None,
        };
        let authorized = AuthorizedCommand {
            tenant_id: input.tenant_id.clone(),
            instance_id: input.instance_id.clone(),
            command_id: input.command_id.clone(),
            idempotency_key: input.idempotency_key.clone(),
            correlation_id,
            evaluated_at_epoch_ms: input.occurred_at_epoch_ms,
            actor_proof: credentials.actor_proof,
            actor_proof_kind: ActorProofKind::SignedInternalContext,
            workload_proof: credentials.workload_proof,
            encryption_key_scope: credentials.encryption_key_scope,
            variables: BTreeMap::new(),
            command: Command::MigrateProcessInstance {
                plan: input.plan.clone(),
                occurred_at_epoch_ms: input.occurred_at_epoch_ms,
            },
            resolved_branch_scope,
        };
        let outcome = self
            .engine
            .migrate_instance(&source, &target, authorized, &input.plan, Some(loaded))
            .map_err(|error| error.to_string())?;
        let (migrated, committed_sequence) = match outcome {
            HandleOutcome::Committed(res) => (true, res.version),
            HandleOutcome::Duplicate(res) => (false, res.version),
        };
        Ok(ProcessMigrationExecutionOutcome {
            migrated,
            committed_sequence,
            target_workflow_version: input.plan.target_workflow_version.clone(),
        })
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
        BoundaryRuntimeError::TimerNotFound => {
            ManagementTransportError::NotFound(error.to_string())
        }
        BoundaryRuntimeError::SignalBroadcastLimitExceeded { .. } => {
            ManagementTransportError::InvalidField("signal_ref")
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
    #[allow(clippy::too_many_lines)]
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
            max_signal_broadcast_targets: bpmp_domain_core::DEFAULT_MAX_SIGNAL_BROADCAST_TARGETS,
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
            Arc::clone(&boundary_store),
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

        // Phase 2 RPCs: ListActiveTimers, RescheduleTimer, and BroadcastSignal.
        let timer_key = BoundarySubscriptionKey {
            tenant_id: TenantId::new("tenant-a").unwrap(),
            instance_id: InstanceId::new("inst-timer").unwrap(),
            boundary_event_id: NodeId::new("sla-timeout").unwrap(),
        };
        let signal_key = BoundarySubscriptionKey {
            tenant_id: TenantId::new("tenant-a").unwrap(),
            instance_id: InstanceId::new("inst-sig").unwrap(),
            boundary_event_id: NodeId::new("wait-alert").unwrap(),
        };
        boundary_store
            .apply_projection(
                0,
                2,
                &[
                    crate::BoundaryProjectionMutation::Upsert(
                        crate::ProjectedBoundarySubscription {
                            key: timer_key,
                            attached_node_id: NodeId::new("review").unwrap(),
                            target_node_id: NodeId::new("escalate").unwrap(),
                            cancel_activity: true,
                            trigger: bpmp_domain_core::BoundaryTrigger::Timer {
                                kind: bpmp_domain_core::BoundaryTimerKind::Duration,
                                expression: "PT1H".into(),
                            },
                            armed_at_epoch_ms: 1_000,
                            armed_event_id: "ev-t".into(),
                            timer_schedule: Some(crate::TimerSchedule {
                                due_at_epoch_ms: 5_000,
                                interval_ms: None,
                                remaining_firings: Some(1),
                            }),
                            workflow_type: bpmp_domain_core::WorkflowType::new("wf").unwrap(),
                            workflow_version: bpmp_domain_core::WorkflowVersion::new("1").unwrap(),
                        },
                    ),
                    crate::BoundaryProjectionMutation::Upsert(
                        crate::ProjectedBoundarySubscription {
                            key: signal_key,
                            attached_node_id: NodeId::new("wait-alert").unwrap(),
                            target_node_id: NodeId::new("notify").unwrap(),
                            cancel_activity: true,
                            trigger: bpmp_domain_core::BoundaryTrigger::Signal {
                                signal_ref: "maintenance_window".into(),
                            },
                            armed_at_epoch_ms: 1_000,
                            armed_event_id: "ev-s".into(),
                            timer_schedule: None,
                            workflow_type: bpmp_domain_core::WorkflowType::new("wf").unwrap(),
                            workflow_version: bpmp_domain_core::WorkflowVersion::new("1").unwrap(),
                        },
                    ),
                ],
            )
            .unwrap();

        let listed = service
            .list_active_timers(Request::new(ListActiveTimersRequest {
                tenant_id: "tenant-a".into(),
                instance_id: "inst-timer".into(),
                limit: 10,
            }))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(listed.timers.len(), 1);
        assert_eq!(listed.timers[0].due_at_epoch_ms, 5_000);

        let rescheduled = service
            .reschedule_timer(Request::new(RescheduleTimerRequest {
                tenant_id: "tenant-a".into(),
                instance_id: "inst-timer".into(),
                boundary_event_id: "sla-timeout".into(),
                new_due_at_epoch_ms: 9_000,
            }))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(rescheduled.previous_due_at_epoch_ms, 5_000);
        assert_eq!(rescheduled.new_due_at_epoch_ms, 9_000);

        let broadcast = service
            .broadcast_signal(Request::new(BroadcastSignalRequest {
                tenant_id: "tenant-a".into(),
                project_id: String::new(),
                signal_id: "maint-1".into(),
                signal_ref: "maintenance_window".into(),
                occurred_at_epoch_ms: 3_000,
            }))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(broadcast.matched_instances, 1);
        assert_eq!(broadcast.enqueued_signals, 1);
    }
}
