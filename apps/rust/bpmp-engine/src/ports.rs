use std::sync::Arc;

use bpmp_domain_core::{
    ActorId, CommandId, ConfigError, DomainEvent, IdempotencyKey, InstanceId,
    MigrationValidationReport, PolicyVersion, ProcessMigrationPlan, ResolvedConfigSnapshot,
    TenantId, WorkflowType, WorkflowVersion,
};
use thiserror::Error;

use crate::{AuthorizationAudit, CommittedResult, EventEnvelope, SnapshotEnvelope};

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum ActorProofKind {
    OriginalJwt,
    SignedInternalContext,
    TxnToken,
}

pub struct AuthorizationRequest<'a> {
    pub tenant_id: &'a TenantId,
    pub command_id: &'a CommandId,
    pub evaluated_at_epoch_ms: u64,
    pub actor_proof: &'a [u8],
    pub actor_proof_kind: ActorProofKind,
    pub workload_proof: &'a [u8],
    pub workflow_type: &'a WorkflowType,
    pub workflow_version: &'a WorkflowVersion,
    pub active_node_id: &'a str,
    pub action: &'a str,
    pub project_id: Option<&'a str>,
    pub resource: Option<ResourceAuthorizationContext<'a>>,
}

/// Resource attributes resolved by the Engine or its owning workflow config.
/// The branch path is root-to-leaf; a browser supplied path is never accepted.
pub struct ResourceAuthorizationContext<'a> {
    pub owner_id: &'a str,
    pub resource_type: &'a str,
    pub action: &'a str,
    pub resource_id: &'a str,
    pub resource_owned_by_actor: bool,
    pub branch_path: &'a [String],
    pub queue_id: Option<&'a str>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct AuthorizedPrincipal {
    pub actor_id: ActorId,
    pub roles: Vec<String>,
    pub workload_id: String,
    pub policy_version: PolicyVersion,
    pub bundle_sequence: u64,
    pub revoke_epoch: u64,
    pub matched_grant_ids: Vec<String>,
}

pub trait AuthorizationProviderPort: Send + Sync {
    /// Verifies actor/workload proof scope before the Engine loads resource data.
    ///
    /// # Errors
    ///
    /// Returns an authorization error when either proof is invalid or outside
    /// its validity window.
    fn verify_proofs(&self, request: &AuthorizationRequest<'_>) -> Result<(), AuthorizationError>;

    /// Verifies both identities and authorizes the concrete transition.
    ///
    /// # Errors
    ///
    /// Every verification, scope, validity, revocation, or policy failure is
    /// fail-closed and returned as [`AuthorizationError`].
    fn authorize(
        &self,
        request: &AuthorizationRequest<'_>,
    ) -> Result<AuthorizedPrincipal, AuthorizationError>;
}

#[derive(Debug, Error, Clone, Eq, PartialEq)]
pub enum AuthorizationError {
    #[error("actor proof is invalid: {0}")]
    InvalidActorProof(String),
    #[error("workload proof is invalid: {0}")]
    InvalidWorkloadProof(String),
    #[error("authorization proof scope does not match the command")]
    ScopeMismatch,
    #[error("actor proof is not valid at the injected evaluation time")]
    ActorProofOutsideValidity,
    #[error("workload proof is not valid at the injected evaluation time")]
    WorkloadProofOutsideValidity,
    #[error("actor proof audience does not match the verified workload")]
    WorkloadAudienceMismatch,
    #[error("authorization policy denied the transition: {0}")]
    Denied(String),
    #[error("authorization state is unavailable: {0}")]
    Unavailable(String),
    #[error("verified authorization identity or policy version is invalid")]
    InvalidVerifiedIdentity,
}

#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub struct ConfigurationLookup {
    pub tenant_id: TenantId,
    pub workflow_type: WorkflowType,
    pub workflow_version: WorkflowVersion,
}

pub trait ConfigurationProviderPort: Send + Sync {
    /// Resolves the last valid published snapshot for the complete workflow scope.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] when no valid snapshot exists or validation fails.
    fn resolve(&self, lookup: &ConfigurationLookup) -> Result<ResolvedConfigSnapshot, ConfigError>;
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct LoadedInstance {
    pub snapshot: Option<SnapshotEnvelope>,
    pub events: Vec<EventEnvelope>,
    pub version: u64,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct HistoryPage {
    pub events: Vec<EventEnvelope>,
    pub watermark: u64,
    pub next_after_sequence: Option<u64>,
}

/// Reads authoritative events independently of replay snapshots. The caller
/// must authorize the tenant and instance before invoking this internal port.
#[allow(clippy::missing_errors_doc)]
pub trait HistoryReadPort: Send + Sync {
    fn read_history_page(
        &self,
        tenant_id: &TenantId,
        instance_id: &InstanceId,
        after_sequence: u64,
        limit: usize,
    ) -> Result<HistoryPage, StoreError>;
}

impl<T: HistoryReadPort + ?Sized> HistoryReadPort for Arc<T> {
    fn read_history_page(
        &self,
        tenant_id: &TenantId,
        instance_id: &InstanceId,
        after_sequence: u64,
        limit: usize,
    ) -> Result<HistoryPage, StoreError> {
        (**self).read_history_page(tenant_id, instance_id, after_sequence, limit)
    }
}

pub struct CommitRequest {
    pub tenant_id: TenantId,
    pub instance_id: InstanceId,
    pub actor_id: ActorId,
    pub idempotency_key: IdempotencyKey,
    pub command_id: CommandId,
    pub expected_version: u64,
    pub events: Vec<EventEnvelope>,
    pub snapshot: Option<SnapshotEnvelope>,
    pub authorization_audit: AuthorizationAudit,
    pub result: CommittedResult,
}

impl CommitRequest {
    /// Validates cross-record scope before an adapter creates its atomic batch.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidAuthorizationAudit`] when audit metadata
    /// does not describe exactly this committed command and transition.
    pub fn validate_authorization_audit(&self) -> Result<(), StoreError> {
        let audit = &self.authorization_audit;
        let invalid_resource_branch_scope = if audit.resource_branch_ancestry.is_empty() {
            audit.organization_version != 0
        } else {
            audit.organization_version == 0
                || audit.resource_branch_id.as_deref()
                    != audit.resource_branch_ancestry.last().map(String::as_str)
                || audit
                    .resource_branch_ancestry
                    .iter()
                    .any(|branch| branch.trim().is_empty())
        };
        if audit.tenant_id != self.tenant_id
            || audit.actor_id != self.actor_id
            || audit.command_id != self.command_id
            || audit.policy_version != self.result.policy_version
            || audit.config_version != self.result.config_version
            || audit.decision_id.is_empty()
            || audit.workload_id.is_empty()
            || audit.action.is_empty()
            || audit.matched_grant_ids.is_empty()
            || invalid_resource_branch_scope
            || self.events.iter().any(|event| {
                event.metadata.tenant_id != audit.tenant_id
                    || event.metadata.actor_id != audit.actor_id
                    || event.metadata.causation_command_id != audit.command_id
                    || event.metadata.correlation_id != audit.correlation_id
                    || event.metadata.policy_version != audit.policy_version
                    || event.metadata.config_version != audit.config_version
                    || matches!(
                        &event.event,
                        DomainEvent::WorkflowStarted {
                            resource_branch_id,
                            resource_branch_ancestry,
                            organization_version,
                            ..
                        } if resource_branch_id != &audit.resource_branch_id
                            || resource_branch_ancestry != &audit.resource_branch_ancestry
                            || organization_version != &audit.organization_version
                    )
            })
        {
            return Err(StoreError::InvalidAuthorizationAudit);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum CommitOutcome {
    Committed(CommittedResult),
    Duplicate(CommittedResult),
}

pub trait WorkflowStorePort: Send + Sync {
    /// Finds a previously committed result in the authorized actor scope.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] when the key conflicts or storage is unavailable.
    fn lookup_idempotency(
        &self,
        tenant_id: &TenantId,
        actor_id: &ActorId,
        idempotency_key: &IdempotencyKey,
        command_id: &CommandId,
    ) -> Result<Option<CommittedResult>, StoreError>;

    /// Loads the committed event stream for one tenant-scoped instance.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] when committed data cannot be read safely.
    fn load(
        &self,
        tenant_id: &TenantId,
        instance_id: &InstanceId,
    ) -> Result<LoadedInstance, StoreError>;

    /// Atomically appends events and stores the idempotent command result.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] on version/idempotency conflict, invalid sequence,
    /// or storage failure. No partial event append may be visible on error.
    fn commit(&self, request: CommitRequest) -> Result<CommitOutcome, StoreError>;
}

impl<T: WorkflowStorePort + ?Sized> WorkflowStorePort for Arc<T> {
    fn lookup_idempotency(
        &self,
        tenant_id: &TenantId,
        actor_id: &ActorId,
        idempotency_key: &IdempotencyKey,
        command_id: &CommandId,
    ) -> Result<Option<CommittedResult>, StoreError> {
        (**self).lookup_idempotency(tenant_id, actor_id, idempotency_key, command_id)
    }

    fn load(
        &self,
        tenant_id: &TenantId,
        instance_id: &InstanceId,
    ) -> Result<LoadedInstance, StoreError> {
        (**self).load(tenant_id, instance_id)
    }

    fn commit(&self, request: CommitRequest) -> Result<CommitOutcome, StoreError> {
        (**self).commit(request)
    }
}

impl<T: ConfigurationProviderPort + ?Sized> ConfigurationProviderPort for Arc<T> {
    fn resolve(&self, lookup: &ConfigurationLookup) -> Result<ResolvedConfigSnapshot, ConfigError> {
        (**self).resolve(lookup)
    }
}

impl<T: AuthorizationProviderPort + ?Sized> AuthorizationProviderPort for Arc<T> {
    fn verify_proofs(&self, request: &AuthorizationRequest<'_>) -> Result<(), AuthorizationError> {
        (**self).verify_proofs(request)
    }

    fn authorize(
        &self,
        request: &AuthorizationRequest<'_>,
    ) -> Result<AuthorizedPrincipal, AuthorizationError> {
        (**self).authorize(request)
    }
}

#[derive(Debug, Error, Clone, Eq, PartialEq)]
pub enum StoreError {
    #[error("authoritative command must be forwarded to Raft leader {leader_id:?}")]
    NotLeader {
        leader_id: Option<u64>,
        leader_address: Option<String>,
    },
    #[error("workflow stream version conflict: expected {expected}, actual {actual}")]
    VersionConflict { expected: u64, actual: u64 },
    #[error("idempotency key was already used by another command")]
    IdempotencyConflict,
    #[error("event sequence is not contiguous")]
    NonContiguousSequence,
    #[error("event id has already been committed in this tenant")]
    DuplicateEvent,
    #[error("snapshot scope or sequence is invalid for the commit")]
    InvalidSnapshot,
    #[error("authorization audit does not match the committed command")]
    InvalidAuthorizationAudit,
    #[error("governance transition is stale, malformed, or inconsistent: {0}")]
    InvalidGovernanceTransition(String),
    #[error(
        "workflow payload is unavailable for compliance: scope {key_scope}, key {key_version}, epoch {key_epoch}"
    )]
    DataUnavailableForCompliance {
        key_scope: String,
        key_version: String,
        key_epoch: u64,
    },
    #[error("payload cryptography is unavailable or rejected the payload")]
    CryptoUnavailable,
    #[error("durable event data is corrupt or incompatible: {0}")]
    CorruptData(String),
    #[error("replay exceeds the configured in-memory event bound {configured_limit}")]
    ReplayLimitExceeded { configured_limit: usize },
    #[error("history page size must be between 1 and 100")]
    InvalidHistoryPageSize,
    #[error("store operation failed: {0}")]
    Unavailable(String),
}

/// Policy parameters controlling bounded state/memory lifecycle maintenance
/// (snapshot event pruning, completed-instance archival/TTL, outbox/inbox pruning, compaction).
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct LifecycleMaintenancePolicy {
    pub now_epoch_ms: u64,
    pub prune_pre_snapshot_events: bool,
    pub keep_tail_events_before_snapshot: u64,
    pub completed_instance_ttl_ms: u64,
    pub outbox_retain_tail_records: u64,
    pub idempotency_ttl_ms: u64,
    pub dedup_ttl_ms: u64,
    pub boundary_signal_ttl_ms: u64,
    pub max_records_per_run: u32,
    pub compact_after_prune: bool,
}

impl Default for LifecycleMaintenancePolicy {
    fn default() -> Self {
        Self {
            now_epoch_ms: 0,
            prune_pre_snapshot_events: true,
            keep_tail_events_before_snapshot: 0,
            completed_instance_ttl_ms: 7 * 24 * 60 * 60 * 1_000,
            outbox_retain_tail_records: 1_000,
            idempotency_ttl_ms: 24 * 60 * 60 * 1_000,
            dedup_ttl_ms: 24 * 60 * 60 * 1_000,
            boundary_signal_ttl_ms: 24 * 60 * 60 * 1_000,
            max_records_per_run: 5_000,
            compact_after_prune: true,
        }
    }
}

/// Summary report returned after one bounded lifecycle maintenance pass.
#[derive(Debug, Clone, Default, Eq, PartialEq)]
pub struct LifecycleMaintenanceReport {
    pub pruned_pre_snapshot_events: u64,
    pub archived_completed_instances: u64,
    pub pruned_completed_events: u64,
    pub pruned_completed_snapshots: u64,
    pub pruned_outbox_records: u64,
    pub pruned_idempotency_records: u64,
    pub pruned_dedup_records: u64,
    pub pruned_boundary_signals: u64,
    pub compacted_column_families: Vec<String>,
}

/// Durable storage port for bounded state/memory lifecycle maintenance.
pub trait LifecycleMaintenancePort: Send + Sync {
    /// Executes one bounded pruning/archival/compaction pass according to `policy`.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] when storage inspection, archival, pruning, or compaction fails.
    fn run_lifecycle_maintenance(
        &self,
        policy: &LifecycleMaintenancePolicy,
    ) -> Result<LifecycleMaintenanceReport, StoreError>;
}

impl<T: LifecycleMaintenancePort + ?Sized> LifecycleMaintenancePort for Arc<T> {
    fn run_lifecycle_maintenance(
        &self,
        policy: &LifecycleMaintenancePolicy,
    ) -> Result<LifecycleMaintenanceReport, StoreError> {
        (**self).run_lifecycle_maintenance(policy)
    }
}

/// Input to validate a process instance migration plan via the management API.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ProcessMigrationValidationInput {
    pub tenant_id: TenantId,
    pub instance_id: InstanceId,
    pub workflow_type: WorkflowType,
    pub source_workflow_version: WorkflowVersion,
    pub plan: ProcessMigrationPlan,
}

/// Input to execute a process instance migration via the management API.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ProcessMigrationExecutionInput {
    pub tenant_id: TenantId,
    pub instance_id: InstanceId,
    pub workflow_type: WorkflowType,
    pub source_workflow_version: WorkflowVersion,
    pub plan: ProcessMigrationPlan,
    pub command_id: CommandId,
    pub idempotency_key: IdempotencyKey,
    pub occurred_at_epoch_ms: u64,
}

/// Outcome returned after executing a process instance migration.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ProcessMigrationExecutionOutcome {
    pub migrated: bool,
    pub committed_sequence: u64,
    pub target_workflow_version: WorkflowVersion,
}

/// Management-plane port for deterministic Flowable-parity Process Instance Migration.
pub trait ProcessMigrationServicePort: Send + Sync {
    /// Validates a migration plan against the current instance state without mutating storage.
    ///
    /// # Errors
    ///
    /// Returns an error string when definitions cannot be resolved or instance loading fails.
    fn validate_migration(
        &self,
        input: &ProcessMigrationValidationInput,
    ) -> Result<MigrationValidationReport, String>;

    /// Deterministically migrates a live workflow instance to the target WIR version.
    ///
    /// # Errors
    ///
    /// Returns an error string when validation, authorization, or storage commit fails.
    fn migrate_instance(
        &self,
        input: &ProcessMigrationExecutionInput,
    ) -> Result<ProcessMigrationExecutionOutcome, String>;
}

impl<T: ProcessMigrationServicePort + ?Sized> ProcessMigrationServicePort for Arc<T> {
    fn validate_migration(
        &self,
        input: &ProcessMigrationValidationInput,
    ) -> Result<MigrationValidationReport, String> {
        (**self).validate_migration(input)
    }

    fn migrate_instance(
        &self,
        input: &ProcessMigrationExecutionInput,
    ) -> Result<ProcessMigrationExecutionOutcome, String> {
        (**self).migrate_instance(input)
    }
}
