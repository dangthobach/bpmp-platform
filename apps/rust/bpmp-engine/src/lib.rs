//! BPMP engine application boundary.
//!
//! Production storage, identity, crypto, and transport adapters are deliberately
//! absent from this initial slice. `memory` is suitable only for tests and local
//! development with synthetic data.

mod application;
mod authorization;
mod batch_runtime;
mod boundary_runtime;
pub mod call_activity_propagation;
mod call_activity_runtime;
mod compensation_runtime;
pub mod cron_schedule;
mod data_governance;
mod dead_letter_replay;
mod dispatch_credit;
mod event_codec;
mod governance;
mod governance_transport;
pub mod group_commit;
mod history_transport;
mod local_task_runtime;
mod management_transport;
pub mod memory;
mod outbox;
mod ports;
mod remote_task;
mod remote_worker_coordinator;
mod remote_worker_dispatch;
mod remote_worker_transport;
pub mod runtime_extensions;
mod runtime_ops_grpc;
mod runtime_registry;
mod signal_broadcast_runtime;
mod snapshot_codec;
mod transport;
mod wir_loader;

pub use application::{
    AuthorizationAudit, AuthorizedCommand, CommittedResult, EVENT_SCHEMA_VERSION, Engine,
    EngineError, EventEnvelope, EventMetadata, HandleOutcome, ResolvedBranchScope,
    SnapshotEnvelope, configured_branch_id,
};
pub use authorization::{
    EmbeddedAuthorizationProvider, TXN_TOKEN_ALGORITHM, TXN_TOKEN_MAX_TTL_SECONDS,
    TXN_TOKEN_MEDIA_TYPE, TxnTokenKeyring, TxnTokenVerificationConfig, TxnTokenVerificationError,
    TxnTokenVerifier, VerifiedTxnTokenClaims,
};
pub use batch_runtime::{
    BatchItemExecutorPort, BatchOperationCoordinator, BatchOperationError,
    BatchOperationItemReceipt, BatchOperationKind, BatchOperationRecord, BatchOperationStatus,
    BatchOperationStorePort, InMemoryBatchOperationStore,
};
pub use boundary_runtime::{
    ActiveTimerInfo, BoundaryCommandDispatcherPort, BoundaryDispatchCredentials,
    BoundaryDispatchCredentialsPort, BoundaryDispatchRequest, BoundaryDispatchSource,
    BoundaryEventSourcePort, BoundaryPolicyHandle, BoundaryProjectionMutation,
    BoundaryProjectionRecord, BoundaryRuntime, BoundaryRuntimeError, BoundaryRuntimeStorePort,
    BoundarySignal, BoundarySignalKind, BoundarySubscriptionKey, ClaimedCorrelation, ClaimedTimer,
    ClockPort, DispatchOutcome, EngineBoundaryCommandDispatcher, OutboxBoundaryEventSource,
    ProjectedBoundarySubscription, ProjectionOutcome, SignalEnqueueOutcome, SystemClock,
    TimerDispatchCompletion, TimerSchedule, WorkflowDefinitionProviderPort,
};
pub use call_activity_runtime::{
    CallActivityCoordinator, CallActivityDispatcherPort, CallActivityRunOutcome,
    CallActivityRuntimeError, CallActivityRuntimeStorePort, ChildWorkflowCancelRequest,
    ChildWorkflowStartRequest, ParentCallActivityCompletionRequest,
};
pub use compensation_runtime::{
    CompensationExecutorPort, CompensationRunOutcome, CompensationRuntime,
    CompensationRuntimeError, CompensationStorePort,
};
pub use data_governance::{
    ErasureDecision, ErasureError, ErasureState, PayloadAvailability, PiiReadOutcome,
};
pub use dead_letter_replay::{
    DeadLetterEntry, DeadLetterReplayError, DeadLetterReplayExecutorPort, DeadLetterReplayOutcome,
    DeadLetterReplayRuntime, DeadLetterReplayStorePort,
};
pub use dispatch_credit::{CreditController, CreditError, DispatchLimits};
pub use event_codec::{EventCodec, EventCodecError};
pub use governance::{
    GovernanceCommandContext, GovernanceTransitionError, GovernanceTransitionPlan,
    prepare_abort_and_reconcile,
};
pub use governance_transport::{
    EngineGovernanceHandlerPort, GovernanceTransportError, GrpcEngineGovernanceService,
};
pub use history_transport::GrpcEngineHistoryService;
pub use local_task_runtime::{
    LocalTaskActivation, LocalTaskCompletionDispatcherPort, LocalTaskExecutionOutcome,
    LocalTaskExecutorPort, LocalTaskKind, LocalTaskRetryPolicy, LocalTaskRetryPolicyHandle,
    LocalTaskRunOutcome, LocalTaskRuntime, LocalTaskRuntimeError, LocalTaskRuntimeStorePort,
    RetryingLocalTaskExecutor,
};
pub use management_transport::{
    EngineProcessMigrationService, GrpcEngineManagementService, ManagementTransportError,
};
pub use runtime_ops_grpc::GrpcRuntimeOperationsService;
pub use outbox::{
    IntegrationEventPublisherPort, OutboxError, OutboxPublisher, OutboxPublisherConfig,
    OutboxRecord, OutboxStorePort, PublishAcknowledgement, PublishBatchOutcome, RetryDelayPort,
    should_publish_for_history_level,
};
pub use ports::{
    ActorProofKind, AuthorizationError, AuthorizationProviderPort, AuthorizationRequest,
    AuthorizedPrincipal, CommitOutcome, CommitRequest, ConfigurationLookup,
    ConfigurationProviderPort, HistoryPage, HistoryReadPort, LifecycleMaintenancePolicy,
    LifecycleMaintenancePort, LifecycleMaintenanceReport, LoadedInstance,
    ProcessMigrationExecutionInput, ProcessMigrationExecutionOutcome, ProcessMigrationServicePort,
    ProcessMigrationValidationInput, ResourceAuthorizationContext, StoreError, WorkflowStorePort,
};
pub use remote_task::{
    RemoteTask, RemoteTaskClaim, RemoteTaskClaimRequest, RemoteTaskCompletionPort,
    RemoteTaskEnqueueOutcome, RemoteTaskError, RemoteTaskFailureOutcome, RemoteTaskIngressPort,
    RemoteTaskStorePort,
};
pub use remote_worker_coordinator::{
    RemoteAssignmentTokenPort, RemoteAssignmentTokenRequest, RemoteTaskInputProviderPort,
    RemoteWorkerCoordinator, RemoteWorkerPolicyActivationPort, RemoteWorkerPolicyHandle,
    RemoteWorkerVerifierPort, VerifiedRemoteWorker, decode_workflow_variables_json,
    encode_workflow_variables_json,
};
pub use remote_worker_dispatch::{
    RemoteDispatchError, RemoteDispatchRegistry, RemoteTaskAcknowledgement, RemoteWorkerLimits,
    RemoteWorkerRegistration,
};
pub use remote_worker_transport::{
    GrpcRemoteWorkerDispatchService, RemoteWorkerStreamHandlerPort, RemoteWorkerStreamLimits,
    RemoteWorkerTransportError,
};
pub use runtime_registry::{
    MigrationSafePoint, ResolvedGovernancePolicy, RuntimeConfigurationUpdate,
    RuntimeGovernancePolicyUpdate, RuntimeReferenceKind, RuntimeRegistry, RuntimeRegistryError,
    RuntimeSafePointGate, RuntimeScopeDescriptor, RuntimeWorkPermit,
    configuration_publication_matches_scope,
};
pub use signal_broadcast_runtime::{
    SignalBroadcastCoordinator, SignalBroadcastError, SignalBroadcastRunOutcome,
    SignalBroadcastStorePort,
};
pub use snapshot_codec::{SNAPSHOT_SCHEMA_VERSION, SnapshotCodec, SnapshotCodecError};
pub use transport::{
    AuthoritativeCommandHandler, BranchScopeResolverPort, CommandDefinitionProviderPort,
    EngineCommandHandlerPort, GrpcEngineCommandService, GrpcTransportConfig,
    SafePointCommandHandler, TransportError,
};
pub use wir_loader::{WirLoadError, WirLoader};
