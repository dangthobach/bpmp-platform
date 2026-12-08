use std::collections::BTreeMap;

use bpmp_domain_core::{
    ActorId, Command, CommandId, ConfigError, ConfigVersion, CorrelationId, DecisionContext,
    DomainError, DomainEvent, ExtensionPropertyValue, IdempotencyKey, InstanceId, InstanceState,
    KeyScope, MigrationValidationReport, PolicyVersion, ProcessMigrationPlan, ProjectId,
    ResolvedConfigSnapshot, TenantId, WorkflowDefinition, WorkflowType, WorkflowValue,
    WorkflowVersion, decide, decide_migration, evolve, rehydrate, validate_migration_plan,
};
use thiserror::Error;

use crate::ports::{
    ActorProofKind, AuthorizationError, AuthorizationProviderPort, AuthorizationRequest,
    CommitOutcome, CommitRequest, ConfigurationLookup, ConfigurationProviderPort, LoadedInstance,
    ResourceAuthorizationContext, StoreError, WorkflowStorePort,
};

/// Immutable wire-contract version for `bpmp.engine.v1.EventEnvelope`.
pub const EVENT_SCHEMA_VERSION: u32 = 2;

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct AuthorizedCommand {
    pub tenant_id: TenantId,
    pub instance_id: InstanceId,
    pub command_id: CommandId,
    pub idempotency_key: IdempotencyKey,
    pub correlation_id: CorrelationId,
    pub evaluated_at_epoch_ms: u64,
    pub actor_proof: Vec<u8>,
    pub actor_proof_kind: ActorProofKind,
    pub workload_proof: Vec<u8>,
    pub encryption_key_scope: KeyScope,
    pub variables: BTreeMap<String, WorkflowValue>,
    pub command: Command,
    /// Canonical scope resolved by the owning organization service. Never map
    /// this field from a client command payload.
    pub resolved_branch_scope: Option<ResolvedBranchScope>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ResolvedBranchScope {
    pub branch_id: String,
    /// Canonical root-to-leaf path returned by the organization owner.
    pub ancestry: Vec<String>,
    pub organization_version: u64,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct AuthorizationAudit {
    pub decision_id: String,
    pub tenant_id: TenantId,
    pub actor_id: ActorId,
    pub workload_id: String,
    pub roles: Vec<String>,
    pub action: String,
    pub workflow_type: WorkflowType,
    pub workflow_version: WorkflowVersion,
    pub instance_id: InstanceId,
    pub active_node_id: String,
    pub policy_version: PolicyVersion,
    pub config_version: ConfigVersion,
    pub bundle_sequence: u64,
    pub revoke_epoch: u64,
    pub occurred_at_epoch_ms: u64,
    pub command_id: CommandId,
    pub correlation_id: CorrelationId,
    pub matched_grant_ids: Vec<String>,
    pub resource_branch_id: Option<String>,
    pub resource_branch_ancestry: Vec<String>,
    pub organization_version: u64,
    pub encryption_key_scope: KeyScope,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct EventMetadata {
    pub event_id: String,
    pub tenant_id: TenantId,
    pub instance_id: InstanceId,
    pub sequence: u64,
    pub schema_version: u32,
    pub correlation_id: CorrelationId,
    pub causation_command_id: CommandId,
    pub occurred_at_epoch_ms: u64,
    pub config_version: ConfigVersion,
    pub policy_version: PolicyVersion,
    pub actor_id: ActorId,
    pub encryption_key_scope: KeyScope,
    pub workflow_type: WorkflowType,
    pub workflow_version: WorkflowVersion,
    pub project_id: Option<ProjectId>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct EventEnvelope {
    pub metadata: EventMetadata,
    pub event: DomainEvent,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct SnapshotEnvelope {
    pub tenant_id: TenantId,
    pub instance_id: InstanceId,
    pub workflow_type: WorkflowType,
    pub workflow_version: WorkflowVersion,
    pub state: InstanceState,
    pub config_version: ConfigVersion,
    pub policy_version: PolicyVersion,
    pub encryption_key_scope: KeyScope,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct CommittedResult {
    pub version: u64,
    pub event_ids: Vec<String>,
    pub config_version: ConfigVersion,
    pub policy_version: PolicyVersion,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum HandleOutcome {
    Committed(CommittedResult),
    Duplicate(CommittedResult),
}

pub struct Engine<C, S, A> {
    configuration: C,
    store: S,
    authorization: A,
    registry: Option<std::sync::Arc<crate::RuntimeRegistry>>,
}

impl<C, S, A> Engine<C, S, A>
where
    C: ConfigurationProviderPort,
    S: WorkflowStorePort,
    A: AuthorizationProviderPort,
{
    pub const fn new(configuration: C, store: S, authorization: A) -> Self {
        Self {
            configuration,
            store,
            authorization,
            registry: None,
        }
    }

    pub const fn with_runtime_registry(
        configuration: C,
        store: S,
        authorization: A,
        registry: std::sync::Arc<crate::RuntimeRegistry>,
    ) -> Self {
        Self {
            configuration,
            store,
            authorization,
            registry: Some(registry),
        }
    }

    pub const fn store(&self) -> &S {
        &self.store
    }

    pub const fn authorization(&self) -> &A {
        &self.authorization
    }

    /// Verifies actor and workload proofs before a transport adapter loads
    /// tenant-scoped resource data for authorization.
    #[allow(clippy::missing_errors_doc)]
    pub fn verify_command_proofs(
        &self,
        definition: &WorkflowDefinition,
        request: &AuthorizedCommand,
    ) -> Result<(), EngineError> {
        if request.tenant_id != definition.tenant_id {
            return Err(EngineError::DefinitionTenantMismatch);
        }
        let (active_node_id, action) = transition_selector(definition, &request.command);
        self.authorization.verify_proofs(&AuthorizationRequest {
            tenant_id: &request.tenant_id,
            command_id: &request.command_id,
            evaluated_at_epoch_ms: request.evaluated_at_epoch_ms,
            actor_proof: &request.actor_proof,
            actor_proof_kind: request.actor_proof_kind,
            workload_proof: &request.workload_proof,
            workflow_type: &definition.workflow_type,
            workflow_version: &definition.workflow_version,
            active_node_id,
            action,
            project_id: definition.project_id().map(ProjectId::as_str),
            resource: None,
        })?;
        Ok(())
    }

    /// Re-authorizes a command and commits its resulting events.
    ///
    /// # Errors
    ///
    /// Returns [`EngineError`] when configuration resolution, domain decision,
    /// sequence generation, or the atomic store commit fails.
    pub fn handle(
        &self,
        definition: &WorkflowDefinition,
        request: AuthorizedCommand,
    ) -> Result<HandleOutcome, EngineError> {
        self.handle_preloaded(definition, request, None)
    }

    /// Re-authorizes a command and commits its resulting events, reusing an
    /// already-loaded instance snapshot/tail to avoid double decryption and rehydration.
    ///
    /// # Errors
    ///
    /// Returns [`EngineError`] when configuration resolution, domain decision,
    /// sequence generation, or the atomic store commit fails.
    #[allow(clippy::too_many_lines)]
    pub fn handle_preloaded(
        &self,
        definition: &WorkflowDefinition,
        request: AuthorizedCommand,
        preloaded: Option<LoadedInstance>,
    ) -> Result<HandleOutcome, EngineError> {
        self.verify_command_proofs(definition, &request)?;
        let (active_node_id, action) = transition_selector(definition, &request.command);
        let is_start = matches!(
            &request.command,
            Command::StartWorkflow { .. } | Command::StartChildWorkflow { .. }
        );
        let start_branch_id = if is_start {
            configured_branch_id(definition)?
        } else {
            None
        };
        if let Some(scope) = &request.resolved_branch_scope {
            let expected_branch = if is_start {
                start_branch_id.as_deref()
            } else {
                None
            };
            if scope.branch_id.trim().is_empty()
                || scope.ancestry.is_empty()
                || scope.ancestry.last() != Some(&scope.branch_id)
                || scope.ancestry.iter().any(|branch| branch.trim().is_empty())
                || scope.organization_version == 0
                || expected_branch.is_some_and(|branch| branch != scope.branch_id)
            {
                return Err(EngineError::InvalidResolvedResourceScope);
            }
        } else if start_branch_id.is_some() {
            return Err(EngineError::UnresolvedResourceScope);
        }
        let configuration = self.configuration.resolve(&ConfigurationLookup {
            tenant_id: request.tenant_id.clone(),
            workflow_type: definition.workflow_type.clone(),
            workflow_version: definition.workflow_version.clone(),
        })?;
        let loaded = match preloaded {
            Some(existing) => existing,
            None => self.load_instance(&request)?,
        };
        if loaded
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.workflow_type != definition.workflow_type)
        {
            return Err(EngineError::SnapshotWorkflowMismatch);
        }
        if loaded
            .events
            .iter()
            .any(|event| event.metadata.workflow_type != definition.workflow_type)
        {
            return Err(EngineError::PersistedWorkflowMismatch);
        }
        let history: Vec<_> = loaded
            .events
            .iter()
            .map(|envelope| envelope.event.clone())
            .collect();
        let state = rehydrate(
            loaded
                .snapshot
                .as_ref()
                .map(|snapshot| snapshot.state.clone()),
            &history,
        );
        // Verify effective workflow version (accounting for ProcessInstanceMigrated events).
        let effective_version = state
            .current_workflow_version
            .as_ref()
            .or_else(|| loaded.events.last().map(|e| &e.metadata.workflow_version))
            .or_else(|| loaded.snapshot.as_ref().map(|s| &s.workflow_version));
        if let Some(version) = effective_version
            && version != &definition.workflow_version
        {
            return Err(if loaded.events.is_empty() {
                EngineError::SnapshotWorkflowMismatch
            } else {
                EngineError::PersistedWorkflowMismatch
            });
        }
        let branch_id = if is_start {
            start_branch_id.clone()
        } else {
            state.resource_branch_id.clone()
        };
        let resource_action = workflow_resource_action(&request.command);
        if branch_id.is_some()
            && resource_action.is_some()
            && request.resolved_branch_scope.is_none()
        {
            return Err(EngineError::UnresolvedResourceScope);
        }
        if request
            .resolved_branch_scope
            .as_ref()
            .is_some_and(|scope| Some(scope.branch_id.as_str()) != branch_id.as_deref())
        {
            return Err(EngineError::InvalidResolvedResourceScope);
        }
        let resource_branch_path = request.resolved_branch_scope.as_ref().map_or_else(
            || {
                let state_path_is_canonical = state.organization_version > 0
                    && branch_id.as_deref()
                        == state.resource_branch_ancestry.last().map(String::as_str);
                if state_path_is_canonical {
                    state.resource_branch_ancestry.clone()
                } else {
                    Vec::new()
                }
            },
            |scope| scope.ancestry.clone(),
        );
        let resource = resource_action.map(|resource_action| ResourceAuthorizationContext {
            owner_id: "bpmp-engine",
            resource_type: "workflow_instance",
            action: resource_action,
            resource_id: request.instance_id.as_str(),
            resource_owned_by_actor: is_start,
            branch_path: &resource_branch_path,
            queue_id: None,
        });
        let principal = self.authorization.authorize(&AuthorizationRequest {
            tenant_id: &request.tenant_id,
            command_id: &request.command_id,
            evaluated_at_epoch_ms: request.evaluated_at_epoch_ms,
            actor_proof: &request.actor_proof,
            actor_proof_kind: request.actor_proof_kind,
            workload_proof: &request.workload_proof,
            workflow_type: &definition.workflow_type,
            workflow_version: &definition.workflow_version,
            active_node_id,
            action,
            project_id: definition.project_id().map(ProjectId::as_str),
            resource,
        })?;
        if let Some(result) = self.store.lookup_idempotency(
            &request.tenant_id,
            &principal.actor_id,
            &request.idempotency_key,
            &request.command_id,
        )? {
            return Ok(HandleOutcome::Duplicate(result));
        }
        validate_configuration_binding(&request, &configuration, &principal)?;
        let mut domain_events = decide(
            definition,
            &state,
            &request.command,
            DecisionContext {
                configuration: &configuration,
                variables: &request.variables,
            },
        )?;
        // Enrich events with authoritative instance-scoped metadata (branch & child IDs).
        let effective_root_id = state
            .root_instance_id
            .clone()
            .unwrap_or_else(|| request.instance_id.clone());
        for event in &mut domain_events {
            if let Some(branch_id) = &start_branch_id
                && let DomainEvent::WorkflowStarted {
                    resource_branch_id,
                    resource_branch_ancestry,
                    organization_version,
                    ..
                } = event
            {
                *resource_branch_id = Some(branch_id.clone());
                if let Some(scope) = &request.resolved_branch_scope {
                    resource_branch_ancestry.clone_from(&scope.ancestry);
                    *organization_version = scope.organization_version;
                }
            }
            if let DomainEvent::ChildWorkflowRequested {
                child_instance_id,
                root_instance_id,
                ..
            } = event
            {
                if let Ok(qualified) =
                    InstanceId::new(format!("{}-{}", request.instance_id, child_instance_id))
                {
                    *child_instance_id = qualified;
                }
                if root_instance_id.is_none() {
                    *root_instance_id = Some(effective_root_id.clone());
                }
            }
        }
        let started_instance = domain_events
            .iter()
            .any(|e| matches!(e, DomainEvent::WorkflowStarted { .. }));
        let ended_instance = domain_events.iter().any(|e| {
            matches!(
                e,
                DomainEvent::WorkflowCompleted { .. }
                    | DomainEvent::WorkflowCancelled { .. }
                    | DomainEvent::WorkflowTerminatedForCompliance { .. }
            )
        });
        let envelopes = attach_metadata(
            definition,
            &request,
            &principal.actor_id,
            &configuration,
            loaded.version,
            domain_events,
        )?;
        let result = committed_result(loaded.version, &envelopes, &configuration)?;
        let organization_version = request
            .resolved_branch_scope
            .as_ref()
            .map_or(state.organization_version, |scope| {
                scope.organization_version
            });
        let snapshot =
            snapshot_at_latest_boundary(definition, &request, &configuration, state, &envelopes);
        let authorization_audit = build_authorization_audit(
            definition,
            &request,
            &configuration,
            &principal,
            active_node_id,
            action,
            branch_id.as_deref(),
            &resource_branch_path,
            organization_version,
        );
        let tenant_for_ref = request.tenant_id.clone();
        let commit = self.store.commit(CommitRequest {
            tenant_id: request.tenant_id,
            instance_id: request.instance_id,
            actor_id: principal.actor_id,
            idempotency_key: request.idempotency_key,
            command_id: request.command_id,
            expected_version: loaded.version,
            events: envelopes,
            snapshot,
            authorization_audit,
            result,
        })?;

        if let CommitOutcome::Committed(_) = &commit
            && let Some(registry) = &self.registry
        {
            if started_instance && !ended_instance {
                let _ = registry.acquire_reference(
                    &tenant_for_ref,
                    &definition.workflow_type,
                    &definition.workflow_version,
                    crate::RuntimeReferenceKind::ActiveInstance,
                );
            } else if ended_instance && !started_instance {
                let _ = registry.release_reference(
                    &tenant_for_ref,
                    &definition.workflow_type,
                    &definition.workflow_version,
                    crate::RuntimeReferenceKind::ActiveInstance,
                );
            }
        }

        Ok(match commit {
            CommitOutcome::Committed(result) => HandleOutcome::Committed(result),
            CommitOutcome::Duplicate(result) => HandleOutcome::Duplicate(result),
        })
    }

    /// Validates a migration plan against the live state of one instance without mutating storage.
    ///
    /// # Errors
    ///
    /// Returns [`EngineError`] when the instance cannot be loaded or definitions mismatch.
    pub fn validate_migration(
        &self,
        source: &WorkflowDefinition,
        target: &WorkflowDefinition,
        tenant_id: &TenantId,
        instance_id: &InstanceId,
        plan: &ProcessMigrationPlan,
    ) -> Result<MigrationValidationReport, EngineError> {
        if *tenant_id != source.tenant_id || *tenant_id != target.tenant_id {
            return Err(EngineError::DefinitionTenantMismatch);
        }
        let loaded = self
            .store
            .load(tenant_id, instance_id)
            .map_err(EngineError::from_store_load)?;
        let history: Vec<_> = loaded
            .events
            .iter()
            .map(|envelope| envelope.event.clone())
            .collect();
        let state = rehydrate(
            loaded
                .snapshot
                .as_ref()
                .map(|snapshot| snapshot.state.clone()),
            &history,
        );
        Ok(validate_migration_plan(source, target, &state, plan))
    }

    /// Deterministically migrates a live workflow instance from `source` WIR version to
    /// `target` WIR version, committing `ProcessInstanceMigrated` and an atomic post-migration
    /// snapshot bound to `target.workflow_version`.
    ///
    /// # Errors
    ///
    /// Returns [`EngineError`] on authorization failure, validation mismatch, or commit conflict.
    #[allow(clippy::too_many_lines)]
    pub fn migrate_instance(
        &self,
        source: &WorkflowDefinition,
        target: &WorkflowDefinition,
        request: AuthorizedCommand,
        plan: &ProcessMigrationPlan,
        preloaded: Option<LoadedInstance>,
    ) -> Result<HandleOutcome, EngineError> {
        if request.tenant_id != source.tenant_id || request.tenant_id != target.tenant_id {
            return Err(EngineError::DefinitionTenantMismatch);
        }
        self.verify_command_proofs(source, &request)?;
        let configuration = self.configuration.resolve(&ConfigurationLookup {
            tenant_id: request.tenant_id.clone(),
            workflow_type: target.workflow_type.clone(),
            workflow_version: target.workflow_version.clone(),
        })?;
        let loaded = match preloaded {
            Some(existing) => existing,
            None => self.load_instance(&request)?,
        };
        if loaded
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.workflow_type != source.workflow_type)
        {
            return Err(EngineError::SnapshotWorkflowMismatch);
        }
        if loaded
            .events
            .iter()
            .any(|event| event.metadata.workflow_type != source.workflow_type)
        {
            return Err(EngineError::PersistedWorkflowMismatch);
        }
        let history: Vec<_> = loaded
            .events
            .iter()
            .map(|envelope| envelope.event.clone())
            .collect();
        let state = rehydrate(
            loaded
                .snapshot
                .as_ref()
                .map(|snapshot| snapshot.state.clone()),
            &history,
        );
        let effective_version = state
            .current_workflow_version
            .as_ref()
            .or_else(|| loaded.events.last().map(|e| &e.metadata.workflow_version))
            .or_else(|| loaded.snapshot.as_ref().map(|s| &s.workflow_version));
        if let Some(version) = effective_version
            && version != &source.workflow_version
        {
            return Err(EngineError::PersistedWorkflowMismatch);
        }
        let branch_id = state.resource_branch_id.clone();
        let resource_branch_path = request.resolved_branch_scope.as_ref().map_or_else(
            || {
                let state_path_is_canonical = state.organization_version > 0
                    && branch_id.as_deref()
                        == state.resource_branch_ancestry.last().map(String::as_str);
                if state_path_is_canonical {
                    state.resource_branch_ancestry.clone()
                } else {
                    Vec::new()
                }
            },
            |scope| scope.ancestry.clone(),
        );
        let resource = Some(ResourceAuthorizationContext {
            owner_id: "bpmp-engine",
            resource_type: "workflow_instance",
            action: "workflow.migrate",
            resource_id: request.instance_id.as_str(),
            resource_owned_by_actor: false,
            branch_path: &resource_branch_path,
            queue_id: None,
        });
        let principal = self.authorization.authorize(&AuthorizationRequest {
            tenant_id: &request.tenant_id,
            command_id: &request.command_id,
            evaluated_at_epoch_ms: request.evaluated_at_epoch_ms,
            actor_proof: &request.actor_proof,
            actor_proof_kind: request.actor_proof_kind,
            workload_proof: &request.workload_proof,
            workflow_type: &target.workflow_type,
            workflow_version: &target.workflow_version,
            active_node_id: target.start_node.as_str(),
            action: "MIGRATE_PROCESS_INSTANCE",
            project_id: target.project_id().map(ProjectId::as_str),
            resource,
        })?;
        if let Some(result) = self.store.lookup_idempotency(
            &request.tenant_id,
            &principal.actor_id,
            &request.idempotency_key,
            &request.command_id,
        )? {
            return Ok(HandleOutcome::Duplicate(result));
        }
        validate_configuration_binding(&request, &configuration, &principal)?;
        let domain_events = decide_migration(
            source,
            target,
            &state,
            plan,
            request.evaluated_at_epoch_ms,
        )?;
        let envelopes = attach_metadata(
            target,
            &request,
            &principal.actor_id,
            &configuration,
            loaded.version,
            domain_events,
        )?;
        let result = committed_result(loaded.version, &envelopes, &configuration)?;
        let migrated_state = envelopes
            .iter()
            .fold(state.clone(), |acc, env| evolve(acc, &env.event));
        // Always write an atomic post-migration snapshot bound to the target WIR version.
        let snapshot = Some(SnapshotEnvelope {
            tenant_id: request.tenant_id.clone(),
            instance_id: request.instance_id.clone(),
            workflow_type: target.workflow_type.clone(),
            workflow_version: target.workflow_version.clone(),
            state: migrated_state,
            config_version: configuration.config_version.clone(),
            policy_version: configuration.policy_version.clone(),
            encryption_key_scope: request.encryption_key_scope.clone(),
        });
        let organization_version = request
            .resolved_branch_scope
            .as_ref()
            .map_or(state.organization_version, |scope| {
                scope.organization_version
            });
        let authorization_audit = build_authorization_audit(
            target,
            &request,
            &configuration,
            &principal,
            target.start_node.as_str(),
            "MIGRATE_PROCESS_INSTANCE",
            branch_id.as_deref(),
            &resource_branch_path,
            organization_version,
        );
        let tenant_for_ref = request.tenant_id.clone();
        let commit = self.store.commit(CommitRequest {
            tenant_id: request.tenant_id,
            instance_id: request.instance_id,
            actor_id: principal.actor_id,
            idempotency_key: request.idempotency_key,
            command_id: request.command_id,
            expected_version: loaded.version,
            events: envelopes,
            snapshot,
            authorization_audit,
            result,
        })?;
        if let CommitOutcome::Committed(_) = &commit
            && let Some(registry) = &self.registry
        {
            let _ = registry.release_reference(
                &tenant_for_ref,
                &source.workflow_type,
                &source.workflow_version,
                crate::RuntimeReferenceKind::ActiveInstance,
            );
            let _ = registry.acquire_reference(
                &tenant_for_ref,
                &target.workflow_type,
                &target.workflow_version,
                crate::RuntimeReferenceKind::ActiveInstance,
            );
        }
        Ok(match commit {
            CommitOutcome::Committed(result) => HandleOutcome::Committed(result),
            CommitOutcome::Duplicate(result) => HandleOutcome::Duplicate(result),
        })
    }

    fn load_instance(&self, request: &AuthorizedCommand) -> Result<LoadedInstance, EngineError> {
        self.store
            .load(&request.tenant_id, &request.instance_id)
            .map_err(EngineError::from_store_load)
    }
}

#[allow(clippy::missing_errors_doc)]
pub fn configured_branch_id(
    definition: &WorkflowDefinition,
) -> Result<Option<String>, EngineError> {
    let mut bindings = definition.properties().iter().filter_map(|property| {
        (property.namespace_uri == "urn:bpmp:authorization"
            && property.element_name == "workflow"
            && property.name == "branch-id")
            .then_some(&property.value)
    });
    let Some(binding) = bindings.next() else {
        return Ok(None);
    };
    if bindings.next().is_some() {
        return Err(EngineError::InvalidResourceScopeBinding);
    }
    let ExtensionPropertyValue::String(branch_id) = binding else {
        return Err(EngineError::InvalidResourceScopeBinding);
    };
    if branch_id.trim().is_empty() || branch_id.len() > 128 {
        return Err(EngineError::InvalidResourceScopeBinding);
    }
    Ok(Some(branch_id.clone()))
}

fn workflow_resource_action(command: &Command) -> Option<&'static str> {
    match command {
        Command::StartWorkflow { .. } | Command::StartChildWorkflow { .. } => {
            Some("workflow.start")
        }
        Command::CompleteServiceTask { .. } => Some("task.service.complete"),
        Command::CompleteUserTask { .. } => Some("task.user.complete"),
        Command::CompleteScriptTask { .. } => Some("task.script.complete"),
        Command::CompleteMultiInstanceIteration { .. } => Some("task.multi_instance.complete"),
        Command::TriggerBoundaryEvent { .. } => Some("workflow.boundary.trigger"),
        Command::SuspendWorkflow { .. } => Some("workflow.suspend"),
        Command::ResumeWorkflow { .. } => Some("workflow.resume"),
        Command::CancelWorkflow { .. } => Some("workflow.cancel"),
        Command::SetVariables { .. } => Some("workflow.variables.set"),
        Command::CompleteCallActivity { .. } => Some("task.call_activity.complete"),
        Command::ActivateAdHocActivity { .. } => Some("workflow.adhoc.activate"),
        Command::CompleteAdHocSubProcess { .. } => Some("workflow.adhoc.complete"),
        Command::MigrateProcessInstance { .. } => Some("workflow.migrate"),
        Command::ModifyWorkflowInstance { .. } => Some("workflow.modify"),
        Command::ActivateCase { .. } | Command::EvaluateCaseSentries { .. } => None,
    }
}

fn validate_configuration_binding(
    request: &AuthorizedCommand,
    configuration: &ResolvedConfigSnapshot,
    principal: &crate::AuthorizedPrincipal,
) -> Result<(), EngineError> {
    if configuration.policy_version != principal.policy_version {
        return Err(EngineError::PolicyVersionMismatch {
            configured: configuration.policy_version.clone(),
            authorized: principal.policy_version.clone(),
        });
    }
    if request.encryption_key_scope != configuration.engine.event_payload_key_scope {
        return Err(EngineError::EncryptionKeyScopeMismatch);
    }
    Ok(())
}

fn committed_result(
    current_version: u64,
    events: &[EventEnvelope],
    configuration: &ResolvedConfigSnapshot,
) -> Result<CommittedResult, EngineError> {
    let event_count = u64::try_from(events.len()).map_err(|_| EngineError::SequenceOverflow)?;
    Ok(CommittedResult {
        version: current_version
            .checked_add(event_count)
            .ok_or(EngineError::SequenceOverflow)?,
        event_ids: events
            .iter()
            .map(|event| event.metadata.event_id.clone())
            .collect(),
        config_version: configuration.config_version.clone(),
        policy_version: configuration.policy_version.clone(),
    })
}

#[allow(clippy::too_many_arguments)]
fn build_authorization_audit(
    definition: &WorkflowDefinition,
    request: &AuthorizedCommand,
    configuration: &ResolvedConfigSnapshot,
    principal: &crate::AuthorizedPrincipal,
    active_node_id: &str,
    action: &str,
    resource_branch_id: Option<&str>,
    resource_branch_ancestry: &[String],
    organization_version: u64,
) -> AuthorizationAudit {
    AuthorizationAudit {
        decision_id: format!("allow:{}", request.command_id),
        tenant_id: request.tenant_id.clone(),
        actor_id: principal.actor_id.clone(),
        workload_id: principal.workload_id.clone(),
        roles: principal.roles.clone(),
        action: action.to_owned(),
        workflow_type: definition.workflow_type.clone(),
        workflow_version: definition.workflow_version.clone(),
        instance_id: request.instance_id.clone(),
        active_node_id: active_node_id.to_owned(),
        policy_version: principal.policy_version.clone(),
        config_version: configuration.config_version.clone(),
        bundle_sequence: principal.bundle_sequence,
        revoke_epoch: principal.revoke_epoch,
        occurred_at_epoch_ms: request.evaluated_at_epoch_ms,
        command_id: request.command_id.clone(),
        correlation_id: request.correlation_id.clone(),
        matched_grant_ids: principal.matched_grant_ids.clone(),
        resource_branch_id: resource_branch_id.map(str::to_owned),
        resource_branch_ancestry: resource_branch_ancestry.to_vec(),
        organization_version,
        encryption_key_scope: configuration.engine.authorization_audit_key_scope.clone(),
    }
}

fn transition_selector<'a>(
    definition: &'a WorkflowDefinition,
    command: &'a Command,
) -> (&'a str, &'static str) {
    match command {
        Command::ActivateCase { case_id, .. } => (case_id.as_str(), "ACTIVATE_CASE"),
        Command::EvaluateCaseSentries { case_id, .. } => {
            (case_id.as_str(), "EVALUATE_CASE_SENTRIES")
        }
        Command::StartWorkflow { .. } | Command::StartChildWorkflow { .. } => {
            (definition.start_node.as_str(), "START")
        }
        Command::CompleteServiceTask { node_id, .. } => (node_id.as_str(), "COMPLETE_SERVICE_TASK"),
        Command::CompleteUserTask { node_id, .. } => (node_id.as_str(), "COMPLETE_USER_TASK"),
        Command::CompleteScriptTask { node_id, .. } => (node_id.as_str(), "COMPLETE_SCRIPT_TASK"),
        Command::CompleteMultiInstanceIteration { node_id, .. } => {
            (node_id.as_str(), "COMPLETE_MULTI_INSTANCE_ITERATION")
        }
        Command::TriggerBoundaryEvent {
            boundary_event_id, ..
        } => (boundary_event_id.as_str(), "TRIGGER_BOUNDARY_EVENT"),
        Command::SuspendWorkflow { .. } => (definition.start_node.as_str(), "SUSPEND_WORKFLOW"),
        Command::ResumeWorkflow { .. } => (definition.start_node.as_str(), "RESUME_WORKFLOW"),
        Command::CancelWorkflow { .. } => (definition.start_node.as_str(), "CANCEL_WORKFLOW"),
        Command::SetVariables { .. } => (definition.start_node.as_str(), "SET_VARIABLES"),
        Command::CompleteCallActivity { node_id, .. } => {
            (node_id.as_str(), "COMPLETE_CALL_ACTIVITY")
        }
        Command::ActivateAdHocActivity {
            activity_node_id, ..
        } => (activity_node_id.as_str(), "ACTIVATE_AD_HOC_ACTIVITY"),
        Command::CompleteAdHocSubProcess { ad_hoc_node_id, .. } => {
            (ad_hoc_node_id.as_str(), "COMPLETE_AD_HOC_SUB_PROCESS")
        }
        Command::MigrateProcessInstance { .. } => {
            (definition.start_node.as_str(), "MIGRATE_PROCESS_INSTANCE")
        }
        Command::ModifyWorkflowInstance { .. } => {
            (definition.start_node.as_str(), "MODIFY_WORKFLOW_INSTANCE")
        }
    }
}

fn snapshot_at_latest_boundary(
    definition: &WorkflowDefinition,
    request: &AuthorizedCommand,
    configuration: &ResolvedConfigSnapshot,
    mut state: InstanceState,
    events: &[EventEnvelope],
) -> Option<SnapshotEnvelope> {
    let interval = u64::from(configuration.engine.snapshot_interval_events);
    let mut latest = None;
    for envelope in events {
        state = evolve(state, &envelope.event);
        if envelope.metadata.sequence % interval == 0 {
            latest = Some(SnapshotEnvelope {
                tenant_id: request.tenant_id.clone(),
                instance_id: request.instance_id.clone(),
                workflow_type: definition.workflow_type.clone(),
                workflow_version: definition.workflow_version.clone(),
                state: state.clone(),
                config_version: configuration.config_version.clone(),
                policy_version: configuration.policy_version.clone(),
                encryption_key_scope: request.encryption_key_scope.clone(),
            });
        }
    }
    latest
}

fn attach_metadata(
    definition: &WorkflowDefinition,
    request: &AuthorizedCommand,
    actor_id: &ActorId,
    configuration: &ResolvedConfigSnapshot,
    current_version: u64,
    events: Vec<DomainEvent>,
) -> Result<Vec<EventEnvelope>, EngineError> {
    events
        .into_iter()
        .enumerate()
        .map(|(ordinal, event)| {
            let offset = u64::try_from(ordinal).map_err(|_| EngineError::SequenceOverflow)?;
            let sequence = current_version
                .checked_add(offset)
                .and_then(|value| value.checked_add(1))
                .ok_or(EngineError::SequenceOverflow)?;
            Ok(EventEnvelope {
                metadata: EventMetadata {
                    event_id: format!("{}:{sequence}", request.command_id),
                    tenant_id: request.tenant_id.clone(),
                    instance_id: request.instance_id.clone(),
                    sequence,
                    schema_version: EVENT_SCHEMA_VERSION,
                    correlation_id: request.correlation_id.clone(),
                    causation_command_id: request.command_id.clone(),
                    occurred_at_epoch_ms: event_time(&event),
                    config_version: configuration.config_version.clone(),
                    policy_version: configuration.policy_version.clone(),
                    actor_id: actor_id.clone(),
                    encryption_key_scope: request.encryption_key_scope.clone(),
                    workflow_type: definition.workflow_type.clone(),
                    workflow_version: definition.workflow_version.clone(),
                    project_id: definition.project_id().cloned(),
                },
                event,
            })
        })
        .collect()
}

#[allow(clippy::too_many_lines)]
const fn event_time(event: &DomainEvent) -> u64 {
    match event {
        DomainEvent::CaseActivated {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::CaseSentrySatisfied {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::CasePlanItemTransitioned {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::CaseCompleted {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::WorkflowStarted {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::ServiceTaskActivated {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::ServiceTaskCompleted {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::UserTaskActivated {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::UserTaskCompleted {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::UserTaskCancelled {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::ScriptTaskActivated {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::ScriptTaskCompleted {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::DecisionTaskEvaluated {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::GatewaySplitActivated {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::GatewayTokenArrived {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::GatewayJoined {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::BoundaryEventArmed {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::BoundaryEventsDisarmed {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::MultiInstanceStarted {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::MultiInstanceIterationActivated {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::MultiInstanceIterationCompleted {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::MultiInstanceCompleted {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::BoundaryEventTriggered {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::ScopeEntered {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::ScopeCompleted {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::WorkflowBranchCompleted {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::WorkflowCompleted {
            occurred_at_epoch_ms,
        }
        | DomainEvent::WorkflowTerminatedForCompliance {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::WorkflowSuspended {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::WorkflowResumed {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::WorkflowCancelled {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::VariablesUpdated {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::ScopeCancelled {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::ChildWorkflowRequested {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::ChildWorkflowCompleted {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::ChildWorkflowCancelRequested {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::ErrorPropagated {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::SignalBroadcasted {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::EscalationPropagated {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::CompensationTriggered {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::LifecycleListenerTriggered {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::ProcessInstanceMigrated {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::TransactionCancelled {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::AdHocSubProcessEntered {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::AdHocActivityActivated {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::AdHocSubProcessCompleted {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::WorkflowInstanceModified {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::IncidentRaised {
            occurred_at_epoch_ms,
            ..
        }
        | DomainEvent::IncidentResolved {
            occurred_at_epoch_ms,
            ..
        } => *occurred_at_epoch_ms,
    }
}

#[derive(Debug, Error)]
pub enum EngineError {
    #[error(transparent)]
    Authorization(#[from] AuthorizationError),
    #[error(transparent)]
    Configuration(#[from] ConfigError),
    #[error(transparent)]
    Domain(#[from] DomainError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(
        "workflow payload is unavailable for compliance: scope {key_scope}, key {key_version}, epoch {key_epoch}"
    )]
    DataUnavailableForCompliance {
        key_scope: String,
        key_version: String,
        key_epoch: u64,
    },
    #[error("workflow event sequence overflow")]
    SequenceOverflow,
    #[error("snapshot workflow identity does not match the loaded definition")]
    SnapshotWorkflowMismatch,
    #[error("persisted workflow event identity does not match the loaded definition")]
    PersistedWorkflowMismatch,
    #[error("workflow definition tenant does not match the command tenant")]
    DefinitionTenantMismatch,
    #[error("command encryption key scope does not match the published workflow configuration")]
    EncryptionKeyScopeMismatch,
    #[error("workflow resource scope binding is missing or invalid")]
    InvalidResourceScopeBinding,
    #[error("workflow branch scope was not resolved by the organization owner")]
    UnresolvedResourceScope,
    #[error("resolved workflow branch scope is malformed or does not match the configured branch")]
    InvalidResolvedResourceScope,
    #[error(
        "resolved configuration policy version {configured} differs from authorized policy version {authorized}"
    )]
    PolicyVersionMismatch {
        configured: PolicyVersion,
        authorized: PolicyVersion,
    },
}

impl EngineError {
    fn from_store_load(error: StoreError) -> Self {
        match error {
            StoreError::DataUnavailableForCompliance {
                key_scope,
                key_version,
                key_epoch,
            } => Self::DataUnavailableForCompliance {
                key_scope,
                key_version,
                key_epoch,
            },
            other => Self::Store(other),
        }
    }
}
