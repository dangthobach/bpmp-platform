use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use anyhow::{Context, Result};
use base64::Engine as _;
use bpmp_adapter_identity_jwt::{JwtIdentityVerifier, JwtVerificationConfig};
use bpmp_adapter_kms::{RevocationBarrierPort, VaultTransitKeyManagement};
use bpmp_adapter_policy_bundle::VerifiedAuthorizationStore;
use bpmp_adapter_rocksdb::{RocksDbConfig, RocksDbWorkflowStore};
use bpmp_adapter_wasmtime::{WasmExecutionLimits, WasmModuleCachePool, WasmWorkerConfig};
use bpmp_authz_contracts::authorization::v1::{
    AuthorizationPolicyBundleAcknowledgement, AuthorizationPolicyBundlePublication,
};
use bpmp_authz_contracts::authorization::v1::{SignedActorContext, SignedWorkloadContext};
use bpmp_authz_contracts::{
    AUTHORIZATION_PROOF_SCHEMA_VERSION, ActorProofCodec, AuthorizationArtifactLimits,
    AuthorizationKeyring, AuthorizationProofLimits, Ed25519Signer as AuthorizationSigner,
    WorkloadProofCodec,
};
use bpmp_contracts::Ed25519Verifier;
use bpmp_contracts::configuration::v1 as configurationv1;
use bpmp_domain_core::{
    BoundaryRuntimePolicy, Command, CommandId, ConfigId, ConfigVersion, ConfigurationScope,
    CorrelationId, DEFAULT_HISTORY_LEVEL, DEFAULT_MAX_EXPRESSION_EVAL_STEPS,
    DEFAULT_MAX_LOOP_ITERATIONS, DEFAULT_MAX_SIGNAL_BROADCAST_TARGETS, EnginePolicy,
    EngineWorkerPolicy, HistoryLevel, IdempotencyKey, InstanceId, KeyScope, LocalWasmPolicy,
    PolicyVersion, RemoteWorkerPolicy, ResolvedConfigSnapshot, RetryPolicy, ScopeKind, TenantId,
    WorkflowType, WorkflowValue, WorkflowVersion, rehydrate,
};
use bpmp_engine::{
    ActorProofKind, AuthoritativeCommandHandler, AuthorizationProviderPort, AuthorizedCommand,
    BoundaryDispatchCredentials, BoundaryDispatchCredentialsPort, BoundaryDispatchRequest,
    BoundaryPolicyHandle, BoundaryRuntime, BoundaryRuntimeError, BoundaryRuntimeStorePort,
    BoundarySignal, BoundarySignalKind, BranchScopeResolverPort, CallActivityCoordinator,
    CallActivityDispatcherPort, CallActivityRuntimeError, ChildWorkflowCancelRequest,
    ChildWorkflowStartRequest, CompensationExecutorPort, CompensationRuntime,
    CompensationRuntimeError, CompensationStorePort, ConfigurationLookup,
    ConfigurationProviderPort, DeadLetterEntry, DeadLetterReplayError,
    DeadLetterReplayExecutorPort, DeadLetterReplayRuntime, EmbeddedAuthorizationProvider, Engine,
    EngineBoundaryCommandDispatcher, EngineProcessMigrationService, GrpcEngineCommandService,
    GrpcEngineGovernanceService, GrpcEngineHistoryService, GrpcEngineManagementService,
    GrpcRemoteWorkerDispatchService, GrpcRuntimeOperationsService,
    GrpcTransportConfig, LoadedInstance, LocalTaskActivation, LocalTaskCompletionDispatcherPort,
    LocalTaskExecutionOutcome, LocalTaskExecutorPort, LocalTaskKind, LocalTaskRetryPolicy,
    LocalTaskRetryPolicyHandle, LocalTaskRuntime, LocalTaskRuntimeError, OutboxBoundaryEventSource,
    OutboxError, OutboxPublisher, OutboxPublisherConfig, OutboxRecord, OutboxStorePort,
    ParentCallActivityCompletionRequest, PublishAcknowledgement, RemoteTaskClaim,
    RemoteTaskCompletionPort, RemoteTaskError, RemoteTaskInputProviderPort,
    RemoteWorkerCoordinator, RemoteWorkerPolicyActivationPort, RemoteWorkerPolicyHandle,
    ResolvedBranchScope, RetryDelayPort, RetryingLocalTaskExecutor, RuntimeConfigurationUpdate,
    RuntimeGovernancePolicyUpdate, RuntimeRegistry, RuntimeSafePointGate, SafePointCommandHandler,
    SignalBroadcastCoordinator, StoreError, SystemClock, WirLoader, WorkflowDefinitionProviderPort,
    WorkflowStorePort, configuration_publication_matches_scope, decode_workflow_variables_json,
    encode_workflow_variables_json,
};
use bpmp_governance_domain::GovernancePolicy;
use bpmp_payload_crypto::{AesGcmPayloadCrypto, CryptoError, DataKeyResolverPort, ResolvedDataKey};
use bpmp_raft_state_machine::{AuthoritativeStateMachine, StateMachineLimits, TypeConfig};
use bpmp_transport_observability::{AdmissionLimiter, RequestMetadataLayer, WorkloadAuthorization};
use jsonwebtoken::Algorithm;
use openraft::Raft;
use prost::Message as ProstMessage;
use rdkafka::ClientConfig;
use rdkafka::Message as KafkaMessage;
use rdkafka::consumer::{CommitMode, Consumer, StreamConsumer};
use rdkafka::producer::{FutureProducer, FutureRecord};
use rdkafka::util::Timeout;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::signal;
use tonic::transport::{
    Certificate, Channel, ClientTlsConfig, Endpoint, Identity, Server, ServerTlsConfig,
};
use tracing::{error, info, warn};
use zeroize::Zeroizing;

#[derive(Deserialize)]
struct BranchScopeEnvelope {
    data: Option<BranchScopeDto>,
    error_code: String,
    message: String,
}

#[derive(Deserialize)]
struct BranchScopeDto {
    tenant_id: String,
    branch_id: String,
    organization_version: i64,
    ancestry: Vec<String>,
}

#[derive(Clone)]
struct HttpBranchScopeResolver {
    sender: SyncSender<BranchScopeRequest>,
    endpoint: reqwest::Url,
    timeout: Duration,
}

struct BranchScopeRequest {
    url: reqwest::Url,
    tenant_id: String,
    branch_id: String,
    command_id: String,
    workload_proof_hex: String,
    response: SyncSender<Result<ResolvedBranchScope, String>>,
}

impl BranchScopeResolverPort for HttpBranchScopeResolver {
    fn resolve(
        &self,
        tenant_id: &TenantId,
        branch_id: &str,
        command_id: &CommandId,
        workload_proof: &[u8],
    ) -> Result<ResolvedBranchScope, String> {
        let mut url = self.endpoint.clone();
        url.path_segments_mut()
            .map_err(|_| "branch scope endpoint cannot accept path segments".to_owned())?
            .extend(["internal", "v1", "branch-scopes", branch_id]);
        let mut proof_hex = String::with_capacity(workload_proof.len().saturating_mul(2));
        for byte in workload_proof {
            write!(&mut proof_hex, "{byte:02x}").map_err(|error| error.to_string())?;
        }
        let (response, receiver) = mpsc::sync_channel(1);
        let request = BranchScopeRequest {
            url,
            tenant_id: tenant_id.to_string(),
            branch_id: branch_id.to_owned(),
            command_id: command_id.to_string(),
            workload_proof_hex: proof_hex,
            response,
        };
        self.sender.try_send(request).map_err(|error| match error {
            TrySendError::Full(_) => "organization branch resolver is at capacity".to_owned(),
            TrySendError::Disconnected(_) => {
                "organization branch resolver is unavailable".to_owned()
            }
        })?;
        receiver.recv_timeout(self.timeout).map_err(|error| {
            format!("organization branch resolver timed out or stopped: {error}")
        })?
    }
}

impl HttpBranchScopeResolver {
    fn start(
        config: &crate::config::BranchScopeResolverConfig,
        ca_pem: Vec<u8>,
        identity_pem: Vec<u8>,
    ) -> Result<Self> {
        const QUEUE_CAPACITY_PER_WORKER: usize = 8;
        let endpoint = reqwest::Url::parse(&config.endpoint)
            .context("parse branch-scope resolver endpoint")?;
        let queue_capacity = config
            .max_concurrent_requests
            .checked_mul(QUEUE_CAPACITY_PER_WORKER)
            .context("branch-scope resolver queue capacity overflow")?;
        let (sender, receiver) = mpsc::sync_channel(queue_capacity);
        let receiver = Arc::new(Mutex::new(receiver));
        let (ready_sender, ready_receiver) = mpsc::sync_channel(config.max_concurrent_requests);
        let timeout = Duration::from_millis(config.timeout_ms);

        for worker_id in 0..config.max_concurrent_requests {
            let receiver = Arc::clone(&receiver);
            let ready_sender = ready_sender.clone();
            let ca_pem = ca_pem.clone();
            let identity_pem = identity_pem.clone();
            let worker_timeout = timeout;
            std::thread::Builder::new()
                .name(format!("branch-scope-resolver-{worker_id}"))
                .spawn(move || {
                    let client =
                        build_branch_scope_http_client(&ca_pem, &identity_pem, worker_timeout);
                    let startup_result = client.as_ref().map(|_| ()).map_err(ToString::to_string);
                    if ready_sender.send(startup_result).is_err() {
                        return;
                    }
                    let Ok(client) = client else {
                        return;
                    };
                    loop {
                        let request = receiver
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .recv();
                        let Ok(request) = request else {
                            return;
                        };
                        let result = execute_branch_scope_request(&client, request);
                        // A caller can time out while the bounded worker finishes its request.
                        let _ = result;
                    }
                })
                .context("start branch-scope resolver worker")?;
        }
        drop(ready_sender);
        for _ in 0..config.max_concurrent_requests {
            ready_receiver
                .recv_timeout(timeout)
                .context("branch-scope resolver worker did not initialize")?
                .map_err(anyhow::Error::msg)
                .context("initialize branch-scope resolver worker")?;
        }

        Ok(Self {
            sender,
            endpoint,
            timeout,
        })
    }
}

fn build_branch_scope_http_client(
    ca_pem: &[u8],
    identity_pem: &[u8],
    timeout: Duration,
) -> std::result::Result<reqwest::blocking::Client, reqwest::Error> {
    let ca = reqwest::Certificate::from_pem(ca_pem)?;
    let identity = reqwest::Identity::from_pem(identity_pem)?;
    reqwest::blocking::Client::builder()
        .timeout(timeout)
        .add_root_certificate(ca)
        .identity(identity)
        .build()
}

fn execute_branch_scope_request(
    client: &reqwest::blocking::Client,
    request: BranchScopeRequest,
) -> Result<(), String> {
    let result = (|| {
        let envelope = client
            .get(request.url)
            .header("x-bpmp-workload-proof", request.workload_proof_hex)
            .header("x-bpmp-command-id", request.command_id)
            .send()
            .and_then(reqwest::blocking::Response::error_for_status)
            .map_err(|error| format!("organization branch resolver request failed: {error}"))?
            .json::<BranchScopeEnvelope>()
            .map_err(|error| {
                format!("organization branch resolver response is invalid: {error}")
            })?;
        let scope = envelope.data.ok_or_else(|| {
            format!(
                "organization branch resolver returned {}: {}",
                envelope.error_code, envelope.message
            )
        })?;
        let organization_version = u64::try_from(scope.organization_version)
            .map_err(|_| "organization branch resolver returned an invalid revision".to_owned())?;
        if scope.tenant_id != request.tenant_id
            || scope.branch_id != request.branch_id
            || scope.ancestry.is_empty()
            || scope.ancestry.last().map(String::as_str) != Some(request.branch_id.as_str())
            || scope.ancestry.iter().any(|id| id.trim().is_empty())
            || organization_version == 0
        {
            return Err(
                "organization branch resolver returned a mismatched or invalid scope".into(),
            );
        }
        Ok(ResolvedBranchScope {
            branch_id: scope.branch_id,
            ancestry: scope.ancestry,
            organization_version,
        })
    })();
    request
        .response
        .send(result)
        .map_err(|_| "branch-scope resolver caller stopped waiting".to_owned())
}

fn open_workflow_store(
    config: &RuntimeConfig,
) -> Result<(
    RocksDbWorkflowStore<AesGcmPayloadCrypto<Arc<dyn DataKeyResolverPort>>>,
    Arc<dyn RevocationBarrierPort>,
)> {
    let (resolver, barrier): (Arc<dyn DataKeyResolverPort>, Arc<dyn RevocationBarrierPort>) =
        if let Some(kms) = &config.payload_kms {
            let cached =
                Arc::new(VaultTransitKeyManagement::load(kms.clone())?.into_cached_resolver()?);
            (cached.clone(), cached)
        } else {
            let files = Arc::new(FileDataKeyResolver::load(&config.payload_keys)?);
            (files.clone(), files)
        };
    let crypto = AesGcmPayloadCrypto::new(resolver);
    let rocks = &config.rocksdb;
    Ok((
        RocksDbWorkflowStore::open(
            RocksDbConfig {
                path: config.data_path.clone(),
                max_open_files: rocks.max_open_files,
                write_buffer_size_bytes: rocks.write_buffer_size_bytes,
                max_background_jobs: rocks.max_background_jobs,
                max_replay_events: rocks.max_replay_events,
            },
            crypto,
        )?,
        barrier,
    ))
}

pub fn storage_maintenance(path: &Path, checkpoint: Option<&Path>) -> Result<()> {
    use bpmp_raft_state_machine::AtomicStateStorage;
    let config = RuntimeConfig::load(path)?;
    anyhow::ensure!(
        config.data_path.join("CURRENT").is_file(),
        "existing RocksDB CURRENT file required; maintenance will not create an empty database"
    );
    let (store, _) = open_workflow_store(&config)?;
    let metadata = store
        .authoritative_state_storage(config.raft.max_snapshot_bytes)?
        .load_metadata()?;
    let diagnostics = store.diagnostics()?;
    anyhow::ensure!(
        !diagnostics.values().any(
            |value| value.background_errors.is_some_and(|count| count > 0)
                || value.write_stopped.is_some_and(|value| value > 0)
        ),
        "RocksDB reports a background error or write stall"
    );
    if let Some(destination) = checkpoint {
        store.create_checkpoint(destination)?;
    }
    println!(
        "{}",
        serde_json::to_string(
            &serde_json::json!({"raft_metadata":metadata,"column_families":diagnostics})
        )?
    );
    Ok(())
}

use crate::config::{
    BoundaryWorkerConfig, ConfigurationResolverConfig, KafkaConfig, PayloadKeyConfig,
    RuntimeConfig, VerificationKeyConfig, WasmModuleConfig,
};
use crate::deployment_runtime::{RuntimeDeploymentService, run_runtime_deployment_worker};
use crate::governance_runtime::AuthoritativeGovernanceHandler;
use crate::raft_runtime::{
    ForwardingCommandHandler, PeerDirectory, RaftPeer, RaftWorkflowStore, TonicRaftNetworkFactory,
    TonicRaftPeerService,
};
use crate::remote_worker_runtime::{
    ConfiguredRemoteWorkerVerifier, SignedRemoteAssignmentTokenIssuer,
};

#[allow(clippy::too_many_lines)]
pub async fn run(path: PathBuf) -> Result<()> {
    init_tracing();
    let config = RuntimeConfig::load(&path)?;
    let registry = Arc::new(load_runtime_registry(&config).await?);
    let (initial_boundary_policy, initial_worker_policy) = common_runtime_worker_policy(&registry)?;
    let remote_worker_policy = RemoteWorkerPolicyHandle::new(initial_worker_policy.remote.clone())
        .map_err(anyhow::Error::msg)?;
    let worker_policy = EngineWorkerPolicyHandle::new(initial_worker_policy)?;
    let boundary_policy = BoundaryPolicyHandle::new(initial_boundary_policy);
    let local_task_retry_policy =
        LocalTaskRetryPolicyHandle::new(local_task_retry_policy(&worker_policy.snapshot()?))?;
    let safe_point_gate = RuntimeSafePointGate::default();
    let (store, revocation_barrier) = open_workflow_store(&config)?;
    let store = Arc::new(store);
    let authorization = Arc::new(load_authorization(&config, &store)?);
    let server_certificate = fs::read(&config.tls.server_certificate)?;
    let server_private_key = fs::read(&config.tls.server_private_key)?;
    let client_ca = fs::read(&config.tls.client_ca)?;
    let peer_directory = PeerDirectory::new(
        config.raft.peers.iter().map(|peer| RaftPeer {
            node_id: peer.node_id,
            address: peer.raft_address.clone(),
            tls_domain: peer.tls_domain.clone(),
            certificate_sha256_hex: peer.certificate_sha256_hex.clone(),
        }),
        client_ca.clone(),
        server_certificate.clone(),
        server_private_key.clone(),
        Duration::from_millis(config.raft.rpc_timeout_ms),
        config.raft.peer_max_message_bytes,
    )
    .map_err(anyhow::Error::msg)?;
    let raft_config = Arc::new(
        openraft::Config {
            cluster_name: config.raft.cluster_name.clone(),
            heartbeat_interval: config.raft.heartbeat_interval_ms,
            election_timeout_min: config.raft.election_timeout_min_ms,
            election_timeout_max: config.raft.election_timeout_max_ms,
            snapshot_max_chunk_size: config.raft.snapshot_chunk_bytes,
            max_payload_entries: config.raft.max_payload_entries,
            ..Default::default()
        }
        .validate()?,
    );
    let raft = Raft::<TypeConfig>::new(
        config.raft.node_id,
        raft_config,
        TonicRaftNetworkFactory::new(config.raft.node_id, peer_directory.clone()),
        store.raft_log_storage(),
        AuthoritativeStateMachine::new(
            store.authoritative_state_storage(config.raft.max_snapshot_bytes)?,
            StateMachineLimits {
                max_conditions: config.raft.max_conditions,
                max_mutations: config.raft.max_mutations,
                max_batch_bytes: config.raft.max_batch_bytes,
                max_snapshot_bytes: config.raft.max_snapshot_transfer_bytes,
                snapshot_directory: {
                    fs::create_dir_all(&config.raft.snapshot_directory)?;
                    config.raft.snapshot_directory.clone()
                },
                append_only_column_families: config.raft.append_only_column_families.clone(),
            },
        )?,
    )
    .await?;
    let raft_store = Arc::new(RaftWorkflowStore::new(
        store.clone(),
        raft.clone(),
        tokio::runtime::Handle::current(),
        config.raft.max_inflight_proposals,
        config.raft.max_prepare_attempts,
        Duration::from_millis(config.raft.proposal_timeout_ms),
    )?);

    let branch_scope_resolver = if let Some(resolver_config) = &config.branch_scope_resolver {
        let ca_pem = fs::read(&config.tls.client_ca).context("read branch-scope resolver CA")?;
        let mut identity_pem = fs::read(&config.tls.server_certificate)
            .context("read Engine client certificate for branch-scope resolver")?;
        identity_pem.push(b'\n');
        identity_pem.extend_from_slice(
            &fs::read(&config.tls.server_private_key)
                .context("read Engine client key for branch-scope resolver")?,
        );
        Some(Arc::new(HttpBranchScopeResolver::start(
            resolver_config,
            ca_pem,
            identity_pem,
        )?))
    } else {
        None
    };
    let command_engine = Engine::with_runtime_registry(
        registry.clone(),
        raft_store.clone(),
        authorization.clone(),
        registry.clone(),
    );
    let authoritative_handler = if let Some(resolver) = &branch_scope_resolver {
        AuthoritativeCommandHandler::new_with_branch_scope_resolver(
            command_engine,
            registry.clone(),
            resolver.as_ref().clone(),
        )
    } else {
        AuthoritativeCommandHandler::new(command_engine, registry.clone())
    };
    let local_handler = Arc::new(SafePointCommandHandler::new(
        authoritative_handler,
        safe_point_gate.clone(),
    ));
    let grpc = GrpcEngineCommandService::new(ForwardingCommandHandler::new(
        local_handler.clone(),
        peer_directory.clone(),
        tokio::runtime::Handle::current(),
    ))
    .into_server(GrpcTransportConfig::new(
        config.grpc.max_decoding_bytes,
        config.grpc.max_encoding_bytes,
    )?);
    let governance_grpc = GrpcEngineGovernanceService::new(AuthoritativeGovernanceHandler::new(
        store.clone(),
        raft_store.clone(),
        registry.clone(),
        revocation_barrier,
    ))
    .with_revocation_authorization(
        WorkloadAuthorization::try_new(
            &config.authorization.governance_client_certificate_sha256,
            &["/bpmp.governance.v1.EngineGovernanceService/RevokeDataKeyCache".into()],
        )
        .map_err(anyhow::Error::msg)?,
    )
    .into_server(
        config.grpc.max_decoding_bytes,
        config.grpc.max_encoding_bytes,
    );
    let peer_grpc = TonicRaftPeerService::new(raft.clone(), local_handler, peer_directory.clone())
        .with_deployment_ack_committer(raft_store.clone())
        .into_server(
            config.raft.peer_max_message_bytes,
            config.raft.peer_max_message_bytes,
        );
    let peer_tls = ServerTlsConfig::new()
        .identity(Identity::from_pem(
            server_certificate.clone(),
            server_private_key.clone(),
        ))
        .client_ca_root(Certificate::from_pem(client_ca.clone()));
    let peer_listen_addr = config.raft.peer_listen_addr;
    let peer_request_timeout = Duration::from_millis(config.raft.rpc_timeout_ms);
    let peer_admission_limiter =
        AdmissionLimiter::try_new(config.grpc.admission_rate_rps, config.grpc.admission_burst)
            .map_err(anyhow::Error::msg)
            .context("build Raft peer admission limiter")?;
    let peer_certificate_fingerprints = config
        .raft
        .peers
        .iter()
        .map(|peer| peer.certificate_sha256_hex.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let mut peer_authorized_methods = config
        .raft
        .authorized_methods
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();
    peer_authorized_methods.insert("/bpmp.raft.v1.RaftPeerService/ForwardDeploymentAck".into());
    peer_authorized_methods.insert("/bpmp.raft.v1.RaftPeerService/ForwardDeploymentIntent".into());
    let peer_workload_authorization = WorkloadAuthorization::try_new(
        &peer_certificate_fingerprints,
        &peer_authorized_methods.into_iter().collect::<Vec<_>>(),
    )
    .map_err(anyhow::Error::msg)
    .context("build Raft peer workload authorization")?;
    let peer_server = tokio::spawn(async move {
        Server::builder()
            .layer(
                RequestMetadataLayer::new("bpmp-engine-raft")
                    .with_request_timeout(peer_request_timeout)
                    .with_workload_authorization(peer_workload_authorization)
                    .with_admission_limiter(peer_admission_limiter),
            )
            .tls_config(peer_tls)?
            .add_service(peer_grpc)
            .serve(peer_listen_addr)
            .await
            .context("serve Raft peer gRPC")
    });
    if config.raft.bootstrap && !raft.is_initialized().await? {
        raft.initialize(peer_directory.membership()).await?;
    }

    let commit_notify = raft_store.commit_notify();
    let dispatch_credentials = DispatchCredentialProvider::load(&config, registry.clone())?;
    let scheduler_engine = Engine::with_runtime_registry(
        registry.clone(),
        raft_store.clone(),
        authorization.clone(),
        registry.clone(),
    );
    let boundary_resolver: Option<Arc<dyn BranchScopeResolverPort>> = branch_scope_resolver
        .as_ref()
        .map(|resolver| resolver.clone() as Arc<dyn BranchScopeResolverPort>);
    let dispatcher = EngineBoundaryCommandDispatcher::new(
        scheduler_engine,
        registry.clone(),
        dispatch_credentials,
    )
    .with_branch_scope_resolver(boundary_resolver);
    let boundary = Arc::new(BoundaryRuntime::new_with_handle(
        OutboxBoundaryEventSource::new(raft_store.clone()),
        raft_store.clone(),
        dispatcher,
        SystemClock,
        boundary_policy.clone(),
    ));
    let local_task_credentials = DispatchCredentialProvider::load(&config, registry.clone())?;
    let local_task_engine = Engine::with_runtime_registry(
        registry.clone(),
        raft_store.clone(),
        authorization.clone(),
        registry.clone(),
    );
    let wasm_executor = Arc::new(ConfiguredWasmExecutor::load(
        registry.clone(),
        raft_store.clone(),
        &config.wasm_modules,
    )?);
    let local_tasks = Arc::new(LocalTaskRuntime::new(
        raft_store.clone(),
        raft_store.clone(),
        RetryingLocalTaskExecutor::new_with_handle(
            Arc::clone(&wasm_executor),
            ThreadDelay,
            local_task_retry_policy.clone(),
        )?,
        raft_store.clone(),
        LocalTaskCompletionDispatcher {
            engine: local_task_engine,
            definitions: registry.clone(),
            credentials: local_task_credentials,
            branch_scope_resolver: branch_scope_resolver.clone(),
        },
        usize::try_from(worker_policy.snapshot()?.local_task_batch_size)
            .context("local task batch size exceeds usize")?,
    )?);
    let call_activity_credentials = DispatchCredentialProvider::load(&config, registry.clone())?;
    let call_activity_engine = Engine::with_runtime_registry(
        registry.clone(),
        raft_store.clone(),
        authorization.clone(),
        registry.clone(),
    );
    let call_activities = Arc::new(CallActivityCoordinator::new(
        raft_store.clone(),
        raft_store.clone(),
        raft_store.clone(),
        EngineCallActivityDispatcher {
            engine: call_activity_engine,
            definitions: registry.clone(),
            credentials: call_activity_credentials,
            branch_scope_resolver: branch_scope_resolver.clone(),
        },
        usize::try_from(worker_policy.snapshot()?.local_task_batch_size)
            .context("call activity batch size exceeds usize")?,
    )?);
    let remote_proof_limits = AuthorizationProofLimits::new(
        config.authorization.max_proof_bytes,
        config.authorization.max_roles,
        config.authorization.max_capabilities,
    )?;
    let remote_verifier = ConfiguredRemoteWorkerVerifier::new(
        &config.authorization.remote_workers,
        load_keyring(&config.authorization.workload_keys)?,
        remote_proof_limits,
        config.authorization.clock_skew_seconds,
    )?;
    let remote_token_issuer = SignedRemoteAssignmentTokenIssuer::new(
        config
            .authorization
            .remote_workers
            .assignment_signing_key_id
            .clone(),
        read_exact_32(&config.authorization.remote_workers.assignment_signing_key)?,
    )?;
    let remote_task_credentials = DispatchCredentialProvider::load(&config, registry.clone())?;
    let remote_task_engine = Engine::with_runtime_registry(
        registry.clone(),
        raft_store.clone(),
        authorization.clone(),
        registry.clone(),
    );
    let remote_workers = Arc::new(
        RemoteWorkerCoordinator::new(
            raft_store.clone(),
            RemoteTaskCompletionDispatcher {
                engine: remote_task_engine,
                definitions: registry.clone(),
                credentials: remote_task_credentials,
                branch_scope_resolver: branch_scope_resolver.clone(),
                boundary_store: raft_store.clone(),
            },
            remote_verifier,
            remote_token_issuer,
            SystemClock,
            remote_worker_policy.clone(),
        )
        .map_err(anyhow::Error::msg)?
        .with_input_provider(Arc::new(WorkflowVariableInputProvider {
            store: raft_store.clone(),
        })),
    );
    let remote_grpc = GrpcRemoteWorkerDispatchService::new(remote_workers.clone()).into_server(
        config.grpc.max_decoding_bytes,
        config.grpc.max_encoding_bytes,
    );
    let initial_outbox_config = outbox_publisher_config(&worker_policy.snapshot()?)?;
    let outbox = Arc::new(OutboxPublisher::new(
        raft_store.clone(),
        KafkaPublisher::new(&config.kafka)?,
        ThreadDelay,
        initial_outbox_config,
    ));

    let local_node_id = config.raft.node_id;
    let outbox_store = raft_store.clone();
    let outbox_raft = raft.clone();
    let outbox_worker_policy = worker_policy.clone();
    let outbox_notify = Arc::clone(&commit_notify);
    let outbox_worker = tokio::spawn(async move {
        loop {
            let policy = match outbox_worker_policy.snapshot() {
                Ok(value) => value,
                Err(error) => {
                    error!(%error, "read outbox worker policy");
                    break;
                }
            };
            let interval = Duration::from_millis(policy.poll_interval_ms);
            if !is_current_leader(&outbox_raft, local_node_id) {
                tokio::time::sleep(interval).await;
                continue;
            }
            let checkpoint = match outbox_store.publisher_checkpoint() {
                Ok(value) => value,
                Err(error) => {
                    error!(%error, "read outbox checkpoint");
                    tokio::time::sleep(interval).await;
                    continue;
                }
            };
            let batch_config = match outbox_publisher_config(&policy) {
                Ok(value) => value,
                Err(error) => {
                    error!(%error, "validate outbox worker policy");
                    break;
                }
            };
            let publisher = outbox.clone();
            match tokio::task::spawn_blocking(move || {
                publisher.run_once_with_config(checkpoint, batch_config)
            })
            .await
            {
                Ok(Ok(outcome)) if outcome.published > 0 => {
                    info!(
                        published = outcome.published,
                        checkpoint = outcome.checkpoint,
                        "published engine outbox batch"
                    );
                }
                Ok(Ok(_)) => {}
                Ok(Err(error)) => error!(%error, "publish engine outbox batch"),
                Err(error) => error!(%error, "outbox worker join failure"),
            }
            tokio::select! {
                () = tokio::time::sleep(interval) => {}
                () = outbox_notify.notified() => {}
            }
        }
    });

    let boundary_raft = raft.clone();
    let boundary_safe_point_gate = safe_point_gate.clone();
    let boundary_worker_policy = worker_policy.clone();
    let boundary_notify = Arc::clone(&commit_notify);
    let boundary_worker = tokio::spawn(async move {
        loop {
            let interval = match boundary_worker_policy.snapshot() {
                Ok(policy) => Duration::from_millis(policy.poll_interval_ms),
                Err(error) => {
                    error!(%error, "read boundary worker policy");
                    break;
                }
            };
            if !is_current_leader(&boundary_raft, local_node_id) {
                tokio::time::sleep(interval).await;
                continue;
            }
            let runtime = boundary.clone();
            let gate = boundary_safe_point_gate.clone();
            match tokio::task::spawn_blocking(move || {
                let _permit = gate.enter_work()?;
                runtime.project_once()?;
                runtime.dispatch_due_timers_once()?;
                runtime
                    .dispatch_correlations_once()
                    .map_err(anyhow::Error::from)
            })
            .await
            {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => error!(%error, "run boundary scheduler batch"),
                Err(error) => error!(%error, "boundary worker join failure"),
            }
            tokio::select! {
                () = tokio::time::sleep(interval) => {}
                () = boundary_notify.notified() => {}
            }
        }
    });

    let local_task_raft = raft.clone();
    let local_task_safe_point_gate = safe_point_gate.clone();
    let local_task_worker_policy = worker_policy.clone();
    let local_task_notify = Arc::clone(&commit_notify);
    let local_task_worker = tokio::spawn(async move {
        loop {
            let policy = match local_task_worker_policy.snapshot() {
                Ok(value) => value,
                Err(error) => {
                    error!(%error, "read local task worker policy");
                    break;
                }
            };
            let interval = Duration::from_millis(policy.poll_interval_ms);
            let batch_size = match usize::try_from(policy.local_task_batch_size) {
                Ok(value) => value,
                Err(error) => {
                    error!(%error, "local task batch size exceeds usize");
                    break;
                }
            };
            if !is_current_leader(&local_task_raft, local_node_id) {
                tokio::time::sleep(interval).await;
                continue;
            }
            let runtime = local_tasks.clone();
            let gate = local_task_safe_point_gate.clone();
            match tokio::task::spawn_blocking(move || {
                let _permit = gate.enter_work()?;
                runtime
                    .run_once_with_batch_size(batch_size)
                    .map_err(anyhow::Error::from)
            })
            .await
            {
                Ok(Ok(outcome)) if outcome.executed > 0 => info!(
                    executed = outcome.executed,
                    checkpoint = outcome.checkpoint,
                    "executed local task batch"
                ),
                Ok(Ok(_)) => {}
                Ok(Err(error)) => error!(%error, "execute local task batch"),
                Err(error) => error!(%error, "local task worker join failure"),
            }
            tokio::select! {
                () = tokio::time::sleep(interval) => {}
                () = local_task_notify.notified() => {}
            }
        }
    });

    let call_activity_raft = raft.clone();
    let call_activity_safe_point_gate = safe_point_gate.clone();
    let call_activity_worker_policy = worker_policy.clone();
    let call_activity_notify = Arc::clone(&commit_notify);
    let call_activity_worker = tokio::spawn(async move {
        loop {
            let policy = match call_activity_worker_policy.snapshot() {
                Ok(value) => value,
                Err(error) => {
                    error!(%error, "read call activity worker policy");
                    break;
                }
            };
            let interval = Duration::from_millis(policy.poll_interval_ms);
            let batch_size = match usize::try_from(policy.local_task_batch_size) {
                Ok(value) => value,
                Err(error) => {
                    error!(%error, "call activity batch size exceeds usize");
                    break;
                }
            };
            if !is_current_leader(&call_activity_raft, local_node_id) {
                tokio::time::sleep(interval).await;
                continue;
            }
            let runtime = call_activities.clone();
            let gate = call_activity_safe_point_gate.clone();
            match tokio::task::spawn_blocking(move || {
                let _permit = gate.enter_work()?;
                runtime
                    .run_once_with_batch_size(batch_size)
                    .map_err(anyhow::Error::from)
            })
            .await
            {
                Ok(Ok(outcome)) if outcome.dispatched > 0 => info!(
                    dispatched = outcome.dispatched,
                    checkpoint = outcome.checkpoint,
                    "dispatched call activity batch"
                ),
                Ok(Ok(_)) => {}
                Ok(Err(error)) => error!(%error, "dispatch call activity batch"),
                Err(error) => error!(%error, "call activity worker join failure"),
            }
            tokio::select! {
                () = tokio::time::sleep(interval) => {}
                () = call_activity_notify.notified() => {}
            }
        }
    });

    let signal_broadcast_coordinator = Arc::new(
        SignalBroadcastCoordinator::new(
            raft_store.clone(),
            raft_store.clone(),
            raft_store.clone(),
            boundary_policy.clone(),
            usize::try_from(config.workers.local_task_batch_size)
                .context("signal broadcast batch size exceeds usize")?,
        )
        .map_err(anyhow::Error::from)?,
    );
    let signal_broadcast_raft = raft.clone();
    let signal_broadcast_policy = worker_policy.clone();
    let signal_broadcast_gate = safe_point_gate.clone();
    let signal_broadcast_notify = Arc::clone(&commit_notify);
    let signal_broadcast_worker = tokio::spawn(async move {
        loop {
            let interval = match signal_broadcast_policy.snapshot() {
                Ok(policy) => Duration::from_millis(policy.poll_interval_ms),
                Err(error) => {
                    error!(%error, "read signal broadcast worker policy");
                    break;
                }
            };
            if !is_current_leader(&signal_broadcast_raft, local_node_id) {
                tokio::time::sleep(interval).await;
                continue;
            }
            let coordinator = signal_broadcast_coordinator.clone();
            let gate = signal_broadcast_gate.clone();
            match tokio::task::spawn_blocking(move || {
                let _permit = gate.enter_work()?;
                coordinator.run_once().map_err(anyhow::Error::from)
            })
            .await
            {
                Ok(Ok(outcome)) if outcome.broadcasted > 0 => info!(
                    broadcasted = outcome.broadcasted,
                    matched_instances = outcome.matched_instances,
                    enqueued_signals = outcome.enqueued_signals,
                    checkpoint = outcome.checkpoint,
                    "broadcasted tenant signals"
                ),
                Ok(Ok(_)) => {}
                Ok(Err(error)) => error!(%error, "broadcast tenant signals"),
                Err(error) => error!(%error, "signal broadcast worker join failure"),
            }
            tokio::select! {
                () = tokio::time::sleep(interval) => {}
                () = signal_broadcast_notify.notified() => {}
            }
        }
    });

    let remote_task_raft = raft.clone();
    let remote_task_worker_policy = worker_policy.clone();
    let remote_task_workers = remote_workers.clone();
    let remote_task_notify = Arc::clone(&commit_notify);
    let remote_task_worker = tokio::spawn(async move {
        loop {
            let interval = match remote_task_worker_policy.snapshot() {
                Ok(policy) => Duration::from_millis(policy.poll_interval_ms),
                Err(error) => {
                    error!(%error, "read remote task worker policy");
                    break;
                }
            };
            if !is_current_leader(&remote_task_raft, local_node_id) {
                tokio::time::sleep(interval).await;
                continue;
            }
            let workers = remote_task_workers.clone();
            match tokio::task::spawn_blocking(move || {
                let expired_count = workers.reap_once()?;
                let assigned_count = workers.dispatch_once()?;
                Ok::<_, bpmp_engine::RemoteWorkerTransportError>((expired_count, assigned_count))
            })
            .await
            {
                Ok(Ok((expired_count, assigned_count)))
                    if expired_count > 0 || assigned_count > 0 =>
                {
                    info!(
                        reclaimed = expired_count,
                        dispatched = assigned_count,
                        "processed remote task leases"
                    );
                }
                Ok(Ok(_)) => {}
                Ok(Err(error)) => error!(%error, "process remote task batch"),
                Err(error) => error!(%error, "remote task worker join failure"),
            }
            tokio::select! {
                () = tokio::time::sleep(interval) => {}
                () = remote_task_notify.notified() => {}
            }
        }
    });

    let shared_worker_handles = RuntimeWorkerPolicyHandles {
        workers: worker_policy.clone(),
        boundary: boundary_policy.clone(),
        local_task_retry: local_task_retry_policy.clone(),
        remote: remote_workers.clone(),
    };
    let mut configuration_worker = if let Some(resolver) = config.configuration_resolver.clone() {
        let consumer = configuration_consumer(&config.kafka)?;
        consumer.subscribe(&[&config.kafka.topics.configuration_publications])?;
        let client = connect_configuration_resolver(&config, &resolver).await?;
        let registry = registry.clone();
        let gate = safe_point_gate.clone();
        let handles = shared_worker_handles.clone();
        Some(tokio::spawn(async move {
            run_configuration_reloader(consumer, client, resolver, registry, gate, handles).await
        }))
    } else {
        None
    };
    let policy_consumer = authorization_policy_consumer(&config.kafka, config.raft.node_id)?;
    policy_consumer.subscribe(&[&config.kafka.topics.authorization_policy_bundles])?;
    let policy_acknowledgement_producer =
        authorization_policy_acknowledgement_producer(&config.kafka)?;
    let policy_authorization = authorization.clone();
    let acknowledgement_topic = config
        .kafka
        .topics
        .authorization_policy_bundle_acknowledgements
        .clone();
    let policy_consumer_id = format!("{}-node-{}", config.kafka.client_id, config.raft.node_id);
    let policy_message_timeout_ms = config.kafka.message_timeout_ms;
    let policy_store = store.clone();
    let policy_bundle_worker = tokio::spawn(async move {
        run_authorization_policy_consumer(
            policy_consumer,
            policy_acknowledgement_producer,
            policy_authorization,
            policy_store,
            acknowledgement_topic,
            policy_consumer_id,
            policy_message_timeout_ms,
        )
        .await
    });

    let deployment_verifier = Arc::new(Ed25519Verifier::from_bytes(&read_exact_32(
        &config.wir.verification_key,
    )?)?);
    let deployment_authorization = RuntimeDeploymentService::authorization(&config)?;
    let deployment_service = RuntimeDeploymentService::new(
        Arc::new(config.clone()),
        store.clone(),
        raft_store.clone(),
        deployment_verifier.clone(),
        registry.clone(),
        safe_point_gate.clone(),
        deployment_authorization,
        peer_directory.clone(),
        raft.clone(),
    );
    let deployment_grpc = deployment_service.into_server(
        config.grpc.max_decoding_bytes,
        config.grpc.max_encoding_bytes,
    );
    let history_authorization = WorkloadAuthorization::try_new(
        &config.authorization.history_client_certificate_sha256,
        &["/bpmp.engine.v1.EngineHistoryService/ReadHistoryPage".into()],
    )
    .map_err(anyhow::Error::msg)
    .context("build Engine history workload authorization")?;
    let history_grpc = GrpcEngineHistoryService::new(raft_store.clone(), history_authorization)
        .into_server(
            config.grpc.max_decoding_bytes,
            config.grpc.max_encoding_bytes,
        );
    let management_fingerprints = if config
        .authorization
        .management_client_certificate_sha256
        .is_empty()
    {
        &config.authorization.governance_client_certificate_sha256
    } else {
        &config.authorization.management_client_certificate_sha256
    };
    let management_authorization = WorkloadAuthorization::try_new(
        management_fingerprints,
        &[
            "/bpmp.engine.v1.EngineManagementService/EnqueueBoundarySignal".into(),
            "/bpmp.engine.v1.EngineManagementService/BroadcastSignal".into(),
            "/bpmp.engine.v1.EngineManagementService/RescheduleTimer".into(),
            "/bpmp.engine.v1.EngineManagementService/ListActiveTimers".into(),
            "/bpmp.engine.v1.EngineManagementService/ReplayDeadLetter".into(),
            "/bpmp.engine.v1.EngineManagementService/RunCompensation".into(),
            "/bpmp.engine.v1.EngineManagementService/ValidateProcessMigration".into(),
            "/bpmp.engine.v1.EngineManagementService/MigrateProcessInstance".into(),
            "/bpmp.engine.v1.EngineManagementService/RunLifecycleMaintenance".into(),
        ],
    )
    .map_err(anyhow::Error::msg)
    .context("build Engine management workload authorization")?;
    let migration_credentials = DispatchCredentialProvider::load(&config, registry.clone())?;
    let migration_engine = Engine::with_runtime_registry(
        registry.clone(),
        raft_store.clone(),
        authorization.clone(),
        registry.clone(),
    );
    let migration_branch_resolver: Option<Arc<dyn BranchScopeResolverPort>> = branch_scope_resolver
        .as_ref()
        .map(|resolver| resolver.clone() as Arc<dyn BranchScopeResolverPort>);
    let migration_service = Arc::new(
        EngineProcessMigrationService::new(migration_engine, registry.clone(), migration_credentials)
            .with_branch_scope_resolver(migration_branch_resolver),
    );
    let dead_letter_runtime = Arc::new(DeadLetterReplayRuntime::new(
        raft_store.clone(),
        Arc::new(RemoteTaskDeadLetterReplayExecutor {
            store: raft_store.clone(),
        }),
    ));
    let compensation_store = Arc::new(RaftCompensationStore {
        raft_store: raft_store.clone(),
        registry: registry.clone(),
    });
    let compensation_runtime = Arc::new(
        CompensationRuntime::new(
            compensation_store,
            Arc::new(WasmCompensationExecutor {
                wasm: Arc::clone(&wasm_executor),
                store: raft_store.clone(),
            }),
            128,
        )
        .map_err(anyhow::Error::from)?,
    );
    let management_grpc = GrpcEngineManagementService::new(
        raft_store.clone(),
        boundary_policy.clone(),
        dead_letter_runtime,
        compensation_runtime,
    )
    .with_workload_authorization(management_authorization)
    .with_migration_service(migration_service)
    .with_lifecycle_maintenance(store.clone())
    .with_batch_store(raft_store.clone())
    .into_server(
        config.grpc.max_decoding_bytes,
        config.grpc.max_encoding_bytes,
    );
    let deployment_config = Arc::new(config.clone());
    let deployment_store = store.clone();
    let deployment_raft_store = raft_store.clone();
    let deployment_registry = registry.clone();
    let deployment_gate = safe_point_gate.clone();
    let deployment_worker_handles = shared_worker_handles;
    let deployment_peer_directory = peer_directory.clone();
    let deployment_worker = tokio::spawn(async move {
        run_runtime_deployment_worker(
            deployment_config,
            deployment_store,
            deployment_raft_store,
            deployment_registry,
            deployment_gate,
            deployment_worker_handles,
            deployment_verifier,
            deployment_peer_directory,
            raft.clone(),
        )
        .await
    });

    info!(listen_addr = %config.listen_addr, "starting bpmp-engine");
    let tls = ServerTlsConfig::new()
        .identity(Identity::from_pem(server_certificate, server_private_key))
        .client_ca_root(Certificate::from_pem(client_ca));
    let reflection = config
        .grpc
        .reflection_enabled
        .then(|| {
            tonic_reflection::server::Builder::configure()
                .register_encoded_file_descriptor_set(bpmp_contracts::PUBLIC_FILE_DESCRIPTOR_SET)
                .with_service_name("bpmp.engine.v1.EngineCommandService")
                .with_service_name("bpmp.engine.v1.RemoteWorkerDispatchService")
                .with_service_name("bpmp.governance.v1.EngineGovernanceService")
                .with_service_name("bpmp.engine.v1.EngineDeploymentService")
                .with_service_name("bpmp.engine.v1.EngineHistoryService")
                .with_service_name("bpmp.engine.v1.EngineManagementService")
                .with_service_name("bpmp.engine.v1.RuntimeOperationsService")
                .build_v1()
        })
        .transpose()
        .context("build engine gRPC reflection service")?;
    let public_admission_limiter =
        AdmissionLimiter::try_new(config.grpc.admission_rate_rps, config.grpc.admission_burst)
            .map_err(anyhow::Error::msg)
            .context("build engine admission limiter")?;
    let observability_metrics = Arc::new(crate::observability::EngineMetrics::default());
    let metrics_addr = std::env::var("BPMP_METRICS_ADDR").unwrap_or_else(|_| "0.0.0.0:9090".into());
    if let Ok(metrics_listener) = tokio::net::TcpListener::bind(&metrics_addr).await {
        info!(%metrics_addr, "starting engine observability HTTP server (/healthz, /readyz, /metrics)");
        let metrics_handle = Arc::clone(&observability_metrics);
        tokio::spawn(async move {
            if let Err(err) = crate::observability::serve_observability(metrics_listener, metrics_handle).await {
                warn!(error = %err, "engine observability HTTP server exited");
            }
        });
    } else {
        warn!(%metrics_addr, "failed to bind engine observability HTTP listener");
    }
    observability_metrics
        .ready
        .store(true, std::sync::atomic::Ordering::Release);

    let server = Server::builder()
        .layer(
            RequestMetadataLayer::new("bpmp-engine")
                .with_request_timeout(Duration::from_millis(config.grpc.request_timeout_ms))
                .with_admission_limiter(public_admission_limiter),
        )
        .tls_config(tls)?
        .add_service(grpc)
        .add_service(remote_grpc)
        .add_service(governance_grpc)
        .add_service(deployment_grpc)
        .add_service(history_grpc)
        .add_service(management_grpc)
        .add_service(GrpcRuntimeOperationsService::new().into_server(
            config.grpc.max_decoding_bytes,
            config.grpc.max_encoding_bytes,
        ))
        .add_optional_service(reflection)
        .serve_with_shutdown(config.listen_addr, shutdown());
    tokio::pin!(server);
    let result = if let Some(worker) = configuration_worker.as_mut() {
        tokio::select! {
            server_result = &mut server => server_result.context("serve engine gRPC"),
            policy_result = policy_bundle_worker => match policy_result {
                Ok(Ok(())) => Err(anyhow::anyhow!("authorization policy consumer stopped unexpectedly")),
                Ok(Err(error)) => Err(error.context("authorization policy consumer failed")),
                Err(error) => Err(anyhow::Error::from(error).context("authorization policy consumer join failed")),
            },
            deployment_result = deployment_worker => match deployment_result {
                Ok(Ok(())) => Err(anyhow::anyhow!("runtime deployment worker stopped unexpectedly")),
                Ok(Err(error)) => Err(error.context("runtime deployment worker failed")),
                Err(error) => Err(anyhow::Error::from(error).context("runtime deployment worker join failed")),
            },
            worker_result = worker => match worker_result {
                Ok(Ok(())) => Err(anyhow::anyhow!(
                    "configuration reloader stopped unexpectedly"
                )),
                Ok(Err(error)) => Err(error.context("configuration reloader failed")),
                Err(error) => Err(anyhow::Error::from(error)
                    .context("configuration reloader join failed")),
            },
        }
    } else {
        tokio::select! {
            server_result = &mut server => server_result.context("serve engine gRPC"),
            policy_result = policy_bundle_worker => match policy_result {
                Ok(Ok(())) => Err(anyhow::anyhow!("authorization policy consumer stopped unexpectedly")),
                Ok(Err(error)) => Err(error.context("authorization policy consumer failed")),
                Err(error) => Err(anyhow::Error::from(error).context("authorization policy consumer join failed")),
            },
            deployment_result = deployment_worker => match deployment_result {
                Ok(Ok(())) => Err(anyhow::anyhow!("runtime deployment worker stopped unexpectedly")),
                Ok(Err(error)) => Err(error.context("runtime deployment worker failed")),
                Err(error) => Err(anyhow::Error::from(error).context("runtime deployment worker join failed")),
            },
        }
    };
    outbox_worker.abort();
    boundary_worker.abort();
    local_task_worker.abort();
    call_activity_worker.abort();
    signal_broadcast_worker.abort();
    remote_task_worker.abort();
    if let Some(worker) = configuration_worker {
        worker.abort();
    }
    peer_server.abort();
    result
}

fn authorization_policy_consumer(config: &KafkaConfig, node_id: u64) -> Result<StreamConsumer> {
    let mut client = ClientConfig::new();
    let consumer_group = format!(
        "{}-node-{node_id}",
        config.consumer_groups.authorization_policy_bundles
    );
    if consumer_group.len() > 255 {
        anyhow::bail!("per-node authorization consumer group exceeds Kafka's limit");
    }
    client
        .set("bootstrap.servers", config.brokers.join(","))
        .set("group.id", &consumer_group)
        .set("client.id", &config.client_id)
        .set("enable.auto.commit", "false")
        .set("enable.auto.offset.store", "false")
        .set("auto.offset.reset", "earliest")
        .set(
            "session.timeout.ms",
            config.consumer_session_timeout_ms.to_string(),
        )
        .set(
            "fetch.message.max.bytes",
            config.max_message_bytes.to_string(),
        );
    apply_kafka_security(&mut client, config);
    Ok(client.create()?)
}

fn authorization_policy_acknowledgement_producer(config: &KafkaConfig) -> Result<FutureProducer> {
    let mut client = ClientConfig::new();
    client
        .set("bootstrap.servers", config.brokers.join(","))
        .set("client.id", &config.client_id)
        .set("message.timeout.ms", config.message_timeout_ms.to_string())
        .set("enable.idempotence", "true")
        .set("acks", "all")
        .set(
            "max.in.flight.requests.per.connection",
            config.max_inflight.to_string(),
        );
    apply_kafka_security(&mut client, config);
    Ok(client.create()?)
}

async fn run_authorization_policy_consumer(
    consumer: StreamConsumer,
    producer: FutureProducer,
    authorization: Arc<EmbeddedAuthorizationProvider>,
    store: Arc<RocksDbWorkflowStore<AesGcmPayloadCrypto<Arc<dyn DataKeyResolverPort>>>>,
    acknowledgement_topic: String,
    consumer_id: String,
    message_timeout_ms: u64,
) -> Result<()> {
    loop {
        let message = consumer.recv().await?;
        let payload = message
            .payload()
            .context("authorization publication has no payload")?;
        let publication = AuthorizationPolicyBundlePublication::decode(payload)
            .context("decode authorization policy publication")?;
        if publication.event_id.trim().is_empty()
            || publication.tenant_id.trim().is_empty()
            || publication.bundle_sequence == 0
            || publication.catalog_version == 0
            || publication.published_at_epoch_ms == 0
            || publication.bundle_bytes.is_empty()
        {
            anyhow::bail!("authorization policy publication metadata is invalid");
        }
        let bundle = authorization
            .policies()
            .verify_signed_bundle(&publication.bundle_bytes)
            .context("verify signed authorization policy bundle")?;
        if bundle.tenant_id != publication.tenant_id
            || bundle.bundle_sequence != publication.bundle_sequence
            || bundle.catalog_version != publication.catalog_version
        {
            anyhow::bail!("authorization publication metadata does not match signed bundle");
        }
        let (_, bundle) = authorization
            .policies()
            .install_signed_bundle_durably(&publication.bundle_bytes, |verified, raw| {
                store
                    .persist_verified_authorization_bundle(verified, raw)
                    .map_err(|error| error.to_string())
            })
            .context("durably persist and install authorization policy bundle")?;
        let acknowledgement = AuthorizationPolicyBundleAcknowledgement {
            schema_version: 1,
            acknowledgement_id: format!(
                "{consumer_id}/{}/{}",
                publication.tenant_id, publication.bundle_sequence
            ),
            consumer_id: consumer_id.clone(),
            consumer_type: "bpmp-engine".to_owned(),
            tenant_id: publication.tenant_id.clone(),
            bundle_sequence: publication.bundle_sequence,
            catalog_version: publication.catalog_version,
            bundle_content_hash: bundle.content_hash,
            acknowledged_at_epoch_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_millis()
                .try_into()
                .context("ack timestamp overflow")?,
        };
        let payload = acknowledgement.encode_to_vec();
        producer
            .send(
                FutureRecord::to(&acknowledgement_topic)
                    .key(&publication.tenant_id)
                    .payload(&payload),
                Timeout::After(Duration::from_millis(message_timeout_ms)),
            )
            .await
            .map_err(|(error, _)| error)
            .context("publish authorization bundle acknowledgement")?;
        consumer.commit_message(&message, CommitMode::Sync)?;
        info!(
            tenant_id = publication.tenant_id,
            bundle_sequence = publication.bundle_sequence,
            "installed signed authorization policy bundle"
        );
    }
}

fn is_current_leader(raft: &Raft<TypeConfig>, local_node_id: u64) -> bool {
    raft.metrics().borrow().current_leader == Some(local_node_id)
}

#[derive(Clone)]
struct EngineWorkerPolicyHandle {
    value: Arc<RwLock<EngineWorkerPolicy>>,
}

impl EngineWorkerPolicyHandle {
    fn new(policy: EngineWorkerPolicy) -> Result<Self> {
        validate_worker_policy(&policy)?;
        Ok(Self {
            value: Arc::new(RwLock::new(policy)),
        })
    }

    fn replace(&self, policy: EngineWorkerPolicy) -> Result<()> {
        validate_worker_policy(&policy)?;
        *self
            .value
            .write()
            .map_err(|_| anyhow::anyhow!("engine worker policy lock is poisoned"))? = policy;
        Ok(())
    }

    fn snapshot(&self) -> Result<EngineWorkerPolicy> {
        self.value
            .read()
            .map(|policy| policy.clone())
            .map_err(|_| anyhow::anyhow!("engine worker policy lock is poisoned"))
    }
}

#[derive(Clone)]
pub(crate) struct RuntimeWorkerPolicyHandles {
    workers: EngineWorkerPolicyHandle,
    boundary: BoundaryPolicyHandle,
    local_task_retry: LocalTaskRetryPolicyHandle,
    remote: Arc<dyn RemoteWorkerPolicyActivationPort>,
}

impl RuntimeWorkerPolicyHandles {
    pub(crate) fn replace(
        &self,
        boundary: BoundaryRuntimePolicy,
        workers: EngineWorkerPolicy,
    ) -> Result<()> {
        let retry = local_task_retry_policy(&workers);
        validate_worker_policy(&workers)?;
        retry.validate().map_err(anyhow::Error::from)?;
        self.remote
            .activate(workers.remote.clone())
            .map_err(anyhow::Error::msg)?;
        self.boundary
            .replace(boundary)
            .map_err(anyhow::Error::from)?;
        self.local_task_retry
            .replace(retry)
            .map_err(anyhow::Error::from)?;
        self.workers.replace(workers)
    }
}

fn common_runtime_worker_policy(
    registry: &RuntimeRegistry,
) -> Result<(BoundaryRuntimePolicy, EngineWorkerPolicy)> {
    let mut selected: Option<(BoundaryRuntimePolicy, EngineWorkerPolicy)> = None;
    for scope in registry.installed_scopes()? {
        let configuration = ConfigurationProviderPort::resolve(
            registry,
            &ConfigurationLookup {
                tenant_id: scope.tenant_id,
                workflow_type: scope.workflow_type,
                workflow_version: scope.workflow_version,
            },
        )?;
        let candidate = (
            configuration.engine.boundary_runtime,
            configuration.engine.workers,
        );
        if selected
            .as_ref()
            .is_some_and(|current| current != &candidate)
        {
            anyhow::bail!(
                "engine worker and boundary policies must be identical across installed workflow scopes"
            );
        }
        selected = Some(candidate);
    }
    selected.context("engine has no installed workflow configuration")
}

pub(crate) fn common_runtime_worker_policy_after_updates(
    registry: &RuntimeRegistry,
    updates: &[RuntimeConfigurationUpdate],
) -> Result<Option<(BoundaryRuntimePolicy, EngineWorkerPolicy)>> {
    let mut effective = BTreeMap::new();
    for scope in registry.installed_scopes()? {
        let lookup = ConfigurationLookup {
            tenant_id: scope.tenant_id.clone(),
            workflow_type: scope.workflow_type.clone(),
            workflow_version: scope.workflow_version.clone(),
        };
        if let Ok(configuration) = ConfigurationProviderPort::resolve(registry, &lookup) {
            effective.insert(
                (scope.tenant_id, scope.workflow_type, scope.workflow_version),
                (
                    configuration.engine.boundary_runtime,
                    configuration.engine.workers,
                ),
            );
        }
    }
    for update in updates {
        effective.insert(
            (
                update.tenant_id.clone(),
                update.workflow_type.clone(),
                update.workflow_version.clone(),
            ),
            (
                update.configuration.engine.boundary_runtime.clone(),
                update.configuration.engine.workers.clone(),
            ),
        );
    }
    let mut selected: Option<(BoundaryRuntimePolicy, EngineWorkerPolicy)> = None;
    for candidate in effective.into_values() {
        if selected
            .as_ref()
            .is_some_and(|current| current != &candidate)
        {
            anyhow::bail!(
                "hot engine worker and boundary policies differ across resolved workflow scopes"
            );
        }
        selected = Some(candidate);
    }
    Ok(selected)
}

fn validate_worker_policy(policy: &EngineWorkerPolicy) -> Result<()> {
    outbox_publisher_config(policy)?;
    local_task_retry_policy(policy)
        .validate()
        .map_err(anyhow::Error::from)?;
    if policy.poll_interval_ms == 0 || policy.local_task_batch_size == 0 {
        anyhow::bail!("engine worker policy contains a zero bound");
    }
    Ok(())
}

fn outbox_publisher_config(policy: &EngineWorkerPolicy) -> Result<OutboxPublisherConfig> {
    OutboxPublisherConfig::new(
        usize::try_from(policy.outbox_batch_size).context("outbox batch size exceeds usize")?,
        policy.outbox_retry.max_attempts,
        policy.outbox_retry.initial_backoff_ms,
        policy.outbox_retry.max_backoff_ms,
        policy.outbox_retry.multiplier_millis,
    )
    .map_err(Into::into)
}

const fn local_task_retry_policy(policy: &EngineWorkerPolicy) -> LocalTaskRetryPolicy {
    LocalTaskRetryPolicy {
        max_attempts: policy.local_task_retry.max_attempts,
        initial_backoff_ms: policy.local_task_retry.initial_backoff_ms,
        max_backoff_ms: policy.local_task_retry.max_backoff_ms,
        multiplier_millis: policy.local_task_retry.multiplier_millis,
    }
}

struct ConfiguredWasmExecutor<S> {
    registry: Arc<RuntimeRegistry>,
    store: Arc<S>,
    cache_pool: WasmModuleCachePool,
    modules: BTreeMap<(String, String), Vec<u8>>,
    service_bindings: BTreeMap<String, (String, String)>,
}

impl<S: WorkflowStorePort> ConfiguredWasmExecutor<S> {
    fn load(
        registry: Arc<RuntimeRegistry>,
        store: Arc<S>,
        configured: &[WasmModuleConfig],
    ) -> Result<Self> {
        let mut modules = BTreeMap::new();
        let mut service_bindings = BTreeMap::new();
        for module in configured {
            let key = (
                module.implementation_ref.clone(),
                module.implementation_version.clone(),
            );
            let bytes = fs::read(&module.path)?;
            verify_module_digest(&bytes, &module.implementation_version)?;
            if modules.insert(key.clone(), bytes).is_some() {
                anyhow::bail!("duplicate WASM module registry entry");
            }
            for task_type in &module.service_task_types {
                if service_bindings
                    .insert(task_type.clone(), key.clone())
                    .is_some()
                {
                    anyhow::bail!("duplicate local service task binding for {task_type}");
                }
            }
        }
        let cache_pool = WasmModuleCachePool::new(configured.len().max(16))
            .map_err(|error| anyhow::anyhow!("initialize WASM module cache pool: {error}"))?;
        Ok(Self {
            registry,
            store,
            cache_pool,
            modules,
            service_bindings,
        })
    }
}

fn verify_module_digest(bytes: &[u8], version: &str) -> Result<()> {
    let expected = version
        .strip_prefix("sha256:")
        .context("WASM implementation version must use sha256:<digest>")?;
    let actual =
        Sha256::digest(bytes)
            .iter()
            .fold(String::with_capacity(64), |mut output, byte| {
                let _ = write!(output, "{byte:02x}");
                output
            });
    if actual != expected.to_ascii_lowercase() {
        anyhow::bail!("WASM module digest does not match implementation_version");
    }
    Ok(())
}

impl<S: WorkflowStorePort> LocalTaskExecutorPort for ConfiguredWasmExecutor<S> {
    fn execute(
        &self,
        activation: &LocalTaskActivation,
    ) -> Result<LocalTaskExecutionOutcome, LocalTaskRuntimeError> {
        let module_key = match activation.kind {
            LocalTaskKind::Service => match self.service_bindings.get(&activation.task_type) {
                Some(key) => key.clone(),
                None => return Ok(LocalTaskExecutionOutcome::NotHandled),
            },
            LocalTaskKind::Script | LocalTaskKind::Listener => (
                activation.implementation_ref.clone(),
                activation.implementation_version.clone(),
            ),
        };
        let module = self.modules.get(&module_key).ok_or_else(|| {
            LocalTaskRuntimeError::Execution("pinned WASM module is not installed".into())
        })?;
        let configuration = ConfigurationProviderPort::resolve(
            &*self.registry,
            &ConfigurationLookup {
                tenant_id: activation.tenant_id.clone(),
                workflow_type: activation.workflow_type.clone(),
                workflow_version: activation.workflow_version.clone(),
            },
        )
        .map_err(|error| LocalTaskRuntimeError::Execution(error.to_string()))?;
        let worker_config = WasmWorkerConfig::try_from(&configuration.engine.local_wasm)
            .map_err(|error| LocalTaskRuntimeError::Execution(error.to_string()))?;
        let limits = WasmExecutionLimits::try_from(&configuration.engine.local_wasm)
            .map_err(|error| LocalTaskRuntimeError::Execution(error.to_string()))?;
        let variables_json = match InstanceId::new(activation.instance_id.clone())
            .ok()
            .and_then(|instance_id| self.store.load(&activation.tenant_id, &instance_id).ok())
        {
            Some(loaded) => {
                let events: Vec<_> = loaded.events.iter().map(|event| event.event.clone()).collect();
                let state = rehydrate(loaded.snapshot.map(|snapshot| snapshot.state), &events);
                let encoded = encode_workflow_variables_json(
                    &state.variables,
                    limits.max_input_bytes,
                )
                .map_err(|error| LocalTaskRuntimeError::Execution(error.to_string()))?;
                serde_json::from_slice::<serde_json::Value>(&encoded)
                    .unwrap_or_else(|_| serde_json::json!({}))
            }
            None => serde_json::json!({}),
        };
        let input = serde_json::to_vec(&serde_json::json!({
            "tenant_id": activation.tenant_id.as_str(),
            "instance_id": activation.instance_id,
            "node_id": activation.node_id.as_str(),
            "activation_event_id": activation.event_id,
            "variables": variables_json,
        }))
        .map_err(|error| LocalTaskRuntimeError::Execution(error.to_string()))?;
        let output_bytes = self
            .cache_pool
            .execute(&worker_config, module, &input, &limits)
            .map_err(|error| LocalTaskRuntimeError::Execution(error.to_string()))?;
        let outputs = if output_bytes.is_empty() {
            BTreeMap::new()
        } else {
            decode_workflow_variables_json(&output_bytes)
                .map_err(LocalTaskRuntimeError::Execution)?
        };
        Ok(LocalTaskExecutionOutcome::Completed { outputs })
    }
}

struct LocalTaskCompletionDispatcher<C, S, A> {
    engine: Engine<C, S, A>,
    definitions: Arc<RuntimeRegistry>,
    credentials: DispatchCredentialProvider,
    branch_scope_resolver: Option<Arc<HttpBranchScopeResolver>>,
}

fn resolve_existing_branch_scope<C, S, A>(
    engine: &Engine<C, S, A>,
    resolver: Option<&dyn BranchScopeResolverPort>,
    tenant_id: &TenantId,
    instance_id: &InstanceId,
    command_id: &CommandId,
    workload_proof: &[u8],
) -> Result<(Option<ResolvedBranchScope>, LoadedInstance), String>
where
    C: ConfigurationProviderPort,
    S: WorkflowStorePort,
    A: AuthorizationProviderPort,
{
    let loaded = engine
        .store()
        .load(tenant_id, instance_id)
        .map_err(|error| error.to_string())?;
    let events = loaded
        .events
        .iter()
        .map(|event| event.event.clone())
        .collect::<Vec<_>>();
    let state = rehydrate(
        loaded.snapshot.as_ref().map(|snapshot| snapshot.state.clone()),
        &events,
    );
    let resolved = match state.resource_branch_id {
        Some(branch_id) => Some(
            resolver
                .ok_or_else(|| "branch scope resolver is unavailable".to_owned())?
                .resolve(tenant_id, &branch_id, command_id, workload_proof)?,
        ),
        None => None,
    };
    Ok((resolved, loaded))
}

impl<C, S, A> LocalTaskCompletionDispatcherPort for LocalTaskCompletionDispatcher<C, S, A>
where
    C: ConfigurationProviderPort,
    S: bpmp_engine::WorkflowStorePort,
    A: bpmp_engine::AuthorizationProviderPort,
{
    fn dispatch_completion(
        &self,
        activation: &LocalTaskActivation,
        outputs: BTreeMap<String, WorkflowValue>,
    ) -> Result<(), LocalTaskRuntimeError> {
        let definition = WorkflowDefinitionProviderPort::resolve(
            &*self.definitions,
            &activation.tenant_id,
            &activation.workflow_type,
            &activation.workflow_version,
        )
        .map_err(|error| LocalTaskRuntimeError::Dispatch(error.to_string()))?;
        let identity = format!("local-task:{}", activation.event_id);
        let command_id = CommandId::new(identity.clone())
            .map_err(|error| LocalTaskRuntimeError::Dispatch(error.to_string()))?;
        let request = BoundaryDispatchRequest {
            tenant_id: activation.tenant_id.clone(),
            instance_id: InstanceId::new(activation.instance_id.clone())
                .map_err(|error| LocalTaskRuntimeError::Dispatch(error.to_string()))?,
            command_id: command_id.clone(),
            idempotency_key: IdempotencyKey::new(identity)
                .map_err(|error| LocalTaskRuntimeError::Dispatch(error.to_string()))?,
            correlation_id: CorrelationId::new(format!("local-task:{}", activation.event_id))
                .map_err(|error| LocalTaskRuntimeError::Dispatch(error.to_string()))?,
            command: match activation.kind {
                LocalTaskKind::Service => Command::CompleteServiceTask {
                    node_id: activation.node_id.clone(),
                    outputs,
                    occurred_at_epoch_ms: activation.occurred_at_epoch_ms,
                },
                LocalTaskKind::Script => Command::CompleteScriptTask {
                    node_id: activation.node_id.clone(),
                    outputs,
                    occurred_at_epoch_ms: activation.occurred_at_epoch_ms,
                },
                LocalTaskKind::Listener => {
                    return Ok(());
                }
            },
            source: bpmp_engine::BoundaryDispatchSource::Timer,
            occurred_at_epoch_ms: activation.occurred_at_epoch_ms,
            workflow_type: activation.workflow_type.clone(),
            workflow_version: activation.workflow_version.clone(),
            authorization_context_ref: None,
        };
        let credentials = self
            .credentials
            .resolve(&request)
            .map_err(|error| LocalTaskRuntimeError::Dispatch(error.to_string()))?;
        let (resolved_branch_scope, loaded) = resolve_existing_branch_scope(
            &self.engine,
            self.branch_scope_resolver
                .as_ref()
                .map(|resolver| resolver.as_ref() as &dyn BranchScopeResolverPort),
            &activation.tenant_id,
            &request.instance_id,
            &command_id,
            &credentials.workload_proof,
        )
        .map_err(LocalTaskRuntimeError::Dispatch)?;
        self.engine
            .handle_preloaded(
                &definition,
                AuthorizedCommand {
                    tenant_id: activation.tenant_id.clone(),
                    instance_id: request.instance_id,
                    command_id,
                    idempotency_key: request.idempotency_key,
                    correlation_id: request.correlation_id,
                    evaluated_at_epoch_ms: activation.occurred_at_epoch_ms,
                    actor_proof: credentials.actor_proof,
                    actor_proof_kind: ActorProofKind::SignedInternalContext,
                    workload_proof: credentials.workload_proof,
                    encryption_key_scope: credentials.encryption_key_scope,
                    variables: BTreeMap::new(),
                    command: request.command,
                    resolved_branch_scope,
                },
                Some(loaded),
            )
            .map_err(|error| LocalTaskRuntimeError::Dispatch(error.to_string()))?;
        Ok(())
    }
}

struct RemoteTaskCompletionDispatcher<C, S, A, B> {
    engine: Engine<C, S, A>,
    definitions: Arc<RuntimeRegistry>,
    credentials: DispatchCredentialProvider,
    branch_scope_resolver: Option<Arc<HttpBranchScopeResolver>>,
    boundary_store: Arc<B>,
}

impl<C, S, A, B> RemoteTaskCompletionPort for RemoteTaskCompletionDispatcher<C, S, A, B>
where
    C: ConfigurationProviderPort,
    S: bpmp_engine::WorkflowStorePort,
    A: bpmp_engine::AuthorizationProviderPort,
    B: BoundaryRuntimeStorePort,
{
    fn complete(
        &self,
        claim: &RemoteTaskClaim,
        outputs: BTreeMap<String, bpmp_domain_core::WorkflowValue>,
        occurred_at_epoch_ms: u64,
    ) -> Result<(), RemoteTaskError> {
        let task = &claim.task;
        let definition = WorkflowDefinitionProviderPort::resolve(
            &*self.definitions,
            &task.tenant_id,
            &task.workflow_type,
            &task.workflow_version,
        )
        .map_err(|error| RemoteTaskError::Completion(error.to_string()))?;
        let identity = format!("remote-task:{}", claim.assignment_id);
        let command_id = CommandId::new(identity.clone())
            .map_err(|error| RemoteTaskError::Completion(error.to_string()))?;
        let request = BoundaryDispatchRequest {
            tenant_id: task.tenant_id.clone(),
            instance_id: task.instance_id.clone(),
            command_id: command_id.clone(),
            idempotency_key: IdempotencyKey::new(identity)
                .map_err(|error| RemoteTaskError::Completion(error.to_string()))?,
            correlation_id: task.correlation_id.clone(),
            command: Command::CompleteServiceTask {
                node_id: task.node_id.clone(),
                outputs,
                occurred_at_epoch_ms,
            },
            source: bpmp_engine::BoundaryDispatchSource::ExternalWorker,
            occurred_at_epoch_ms,
            workflow_type: task.workflow_type.clone(),
            workflow_version: task.workflow_version.clone(),
            authorization_context_ref: Some(claim.worker_id.clone()),
        };
        let credentials = self
            .credentials
            .resolve_for_workload(&request, &claim.worker_id)
            .map_err(|error| RemoteTaskError::Completion(error.to_string()))?;
        let scope_workload_proof = self
            .credentials
            .resolve_scope_proof(&request)
            .map_err(|error| RemoteTaskError::Completion(error.to_string()))?;
        let (resolved_branch_scope, loaded) = resolve_existing_branch_scope(
            &self.engine,
            self.branch_scope_resolver
                .as_ref()
                .map(|resolver| resolver.as_ref() as &dyn BranchScopeResolverPort),
            &task.tenant_id,
            &request.instance_id,
            &command_id,
            &scope_workload_proof,
        )
        .map_err(RemoteTaskError::Completion)?;
        self.engine
            .handle_preloaded(
                &definition,
                AuthorizedCommand {
                    tenant_id: task.tenant_id.clone(),
                    instance_id: task.instance_id.clone(),
                    command_id,
                    idempotency_key: request.idempotency_key,
                    correlation_id: task.correlation_id.clone(),
                    evaluated_at_epoch_ms: occurred_at_epoch_ms,
                    actor_proof: credentials.actor_proof,
                    actor_proof_kind: ActorProofKind::SignedInternalContext,
                    workload_proof: credentials.workload_proof,
                    encryption_key_scope: credentials.encryption_key_scope,
                    variables: BTreeMap::new(),
                    command: request.command,
                    resolved_branch_scope,
                },
                Some(loaded),
            )
            .map_err(|error| RemoteTaskError::Completion(error.to_string()))?;
        Ok(())
    }

    fn fail_with_bpmn_error(
        &self,
        claim: &RemoteTaskClaim,
        error_code: &str,
        occurred_at_epoch_ms: u64,
    ) -> Result<(), RemoteTaskError> {
        let signal = BoundarySignal {
            signal_id: format!("remote-bpmn-error:{}", claim.assignment_id),
            tenant_id: claim.task.tenant_id.clone(),
            instance_id: claim.task.instance_id.clone(),
            kind: BoundarySignalKind::Error,
            reference: Some(error_code.to_owned()),
            occurred_at_epoch_ms,
            authorization_context_ref: claim.worker_id.clone(),
        };
        self.boundary_store
            .enqueue_signal(&signal)
            .map(|_| ())
            .map_err(|error| RemoteTaskError::Completion(error.to_string()))
    }
}

struct WorkflowVariableInputProvider<S> {
    store: Arc<S>,
}

impl<S: WorkflowStorePort> RemoteTaskInputProviderPort for WorkflowVariableInputProvider<S> {
    fn load_input_payload(
        &self,
        task: &bpmp_engine::RemoteTask,
        max_input_bytes: usize,
    ) -> Result<(Vec<u8>, String), RemoteTaskError> {
        let loaded = self
            .store
            .load(&task.tenant_id, &task.instance_id)
            .map_err(|error| RemoteTaskError::Store(error.to_string()))?;
        let events: Vec<_> = loaded.events.iter().map(|event| event.event.clone()).collect();
        let state = rehydrate(loaded.snapshot.map(|snapshot| snapshot.state), &events);
        let payload = encode_workflow_variables_json(&state.variables, max_input_bytes)?;
        Ok((payload, "application/json".into()))
    }
}

struct EngineCallActivityDispatcher<C, S, A> {
    engine: Engine<C, S, A>,
    definitions: Arc<RuntimeRegistry>,
    credentials: DispatchCredentialProvider,
    branch_scope_resolver: Option<Arc<HttpBranchScopeResolver>>,
}

impl<C, S, A> CallActivityDispatcherPort for EngineCallActivityDispatcher<C, S, A>
where
    C: ConfigurationProviderPort,
    S: WorkflowStorePort,
    A: AuthorizationProviderPort,
{
    fn start_child_workflow(
        &self,
        request: &ChildWorkflowStartRequest,
    ) -> Result<(), CallActivityRuntimeError> {
        let called_version = match &request.called_version {
            Some(version) => version.clone(),
            None => self
                .definitions
                .active_version(&request.tenant_id, &request.called_workflow)
                .map_err(|error| CallActivityRuntimeError::Dispatch(error.to_string()))?
                .ok_or_else(|| {
                    CallActivityRuntimeError::Dispatch(
                        "no active workflow version installed for called workflow".into(),
                    )
                })?,
        };
        let definition = WorkflowDefinitionProviderPort::resolve(
            &*self.definitions,
            &request.tenant_id,
            &request.called_workflow,
            &called_version,
        )
        .map_err(|error| CallActivityRuntimeError::Dispatch(error.to_string()))?;
        let dispatch_request = BoundaryDispatchRequest {
            tenant_id: request.tenant_id.clone(),
            instance_id: request.child_instance_id.clone(),
            command_id: request.command_id.clone(),
            idempotency_key: request.idempotency_key.clone(),
            correlation_id: request.correlation_id.clone(),
            command: Command::StartChildWorkflow {
                tenant_id: request.tenant_id.clone(),
                parent_instance_id: request.parent_instance_id.clone(),
                parent_node_id: request.parent_call_activity_node_id.clone(),
                root_instance_id: request.root_instance_id.clone(),
                occurred_at_epoch_ms: request.occurred_at_epoch_ms,
            },
            source: bpmp_engine::BoundaryDispatchSource::Timer,
            occurred_at_epoch_ms: request.occurred_at_epoch_ms,
            workflow_type: request.called_workflow.clone(),
            workflow_version: called_version,
            authorization_context_ref: None,
        };
        let credentials = self
            .credentials
            .resolve(&dispatch_request)
            .map_err(|error| CallActivityRuntimeError::Dispatch(error.to_string()))?;
        let resolved_branch_scope = if let Some(branch_id) =
            bpmp_engine::configured_branch_id(&definition)
                .map_err(|error| CallActivityRuntimeError::Dispatch(error.to_string()))?
        {
            let resolver = self.branch_scope_resolver.as_ref().ok_or_else(|| {
                CallActivityRuntimeError::Dispatch("branch scope resolver is unavailable".into())
            })?;
            Some(
                resolver
                    .resolve(
                        &request.tenant_id,
                        &branch_id,
                        &request.command_id,
                        &credentials.workload_proof,
                    )
                    .map_err(CallActivityRuntimeError::Dispatch)?,
            )
        } else {
            None
        };
        self.engine
            .handle(
                &definition,
                AuthorizedCommand {
                    tenant_id: request.tenant_id.clone(),
                    instance_id: request.child_instance_id.clone(),
                    command_id: request.command_id.clone(),
                    idempotency_key: request.idempotency_key.clone(),
                    correlation_id: request.correlation_id.clone(),
                    evaluated_at_epoch_ms: request.occurred_at_epoch_ms,
                    actor_proof: credentials.actor_proof,
                    actor_proof_kind: ActorProofKind::SignedInternalContext,
                    workload_proof: credentials.workload_proof,
                    encryption_key_scope: credentials.encryption_key_scope,
                    variables: request.input_variables.clone(),
                    command: dispatch_request.command,
                    resolved_branch_scope,
                },
            )
            .map(|_| ())
            .map_err(|error| CallActivityRuntimeError::Dispatch(error.to_string()))
    }

    fn complete_call_activity(
        &self,
        request: &ParentCallActivityCompletionRequest,
    ) -> Result<(), CallActivityRuntimeError> {
        let loaded = self
            .engine
            .store()
            .load(&request.tenant_id, &request.parent_instance_id)?;
        let (workflow_type, workflow_version) = instance_workflow_identity(&loaded)?;
        let definition = WorkflowDefinitionProviderPort::resolve(
            &*self.definitions,
            &request.tenant_id,
            &workflow_type,
            &workflow_version,
        )
        .map_err(|error| CallActivityRuntimeError::Dispatch(error.to_string()))?;
        let dispatch_request = BoundaryDispatchRequest {
            tenant_id: request.tenant_id.clone(),
            instance_id: request.parent_instance_id.clone(),
            command_id: request.command_id.clone(),
            idempotency_key: request.idempotency_key.clone(),
            correlation_id: request.correlation_id.clone(),
            command: Command::CompleteCallActivity {
                node_id: request.parent_call_activity_node_id.clone(),
                child_instance_id: request.child_instance_id.clone(),
                outputs: request.outputs.clone(),
                error_code: None,
                occurred_at_epoch_ms: request.occurred_at_epoch_ms,
            },
            source: bpmp_engine::BoundaryDispatchSource::Timer,
            occurred_at_epoch_ms: request.occurred_at_epoch_ms,
            workflow_type,
            workflow_version,
            authorization_context_ref: None,
        };
        let credentials = self
            .credentials
            .resolve(&dispatch_request)
            .map_err(|error| CallActivityRuntimeError::Dispatch(error.to_string()))?;
        let events: Vec<_> = loaded.events.iter().map(|event| event.event.clone()).collect();
        let state = rehydrate(
            loaded.snapshot.as_ref().map(|snapshot| snapshot.state.clone()),
            &events,
        );
        let resolved_branch_scope = if let Some(branch_id) = state.resource_branch_id {
            let resolver = self.branch_scope_resolver.as_ref().ok_or_else(|| {
                CallActivityRuntimeError::Dispatch("branch scope resolver is unavailable".into())
            })?;
            Some(
                resolver
                    .resolve(
                        &request.tenant_id,
                        &branch_id,
                        &request.command_id,
                        &credentials.workload_proof,
                    )
                    .map_err(CallActivityRuntimeError::Dispatch)?,
            )
        } else {
            None
        };
        self.engine
            .handle_preloaded(
                &definition,
                AuthorizedCommand {
                    tenant_id: request.tenant_id.clone(),
                    instance_id: request.parent_instance_id.clone(),
                    command_id: request.command_id.clone(),
                    idempotency_key: request.idempotency_key.clone(),
                    correlation_id: request.correlation_id.clone(),
                    evaluated_at_epoch_ms: request.occurred_at_epoch_ms,
                    actor_proof: credentials.actor_proof,
                    actor_proof_kind: ActorProofKind::SignedInternalContext,
                    workload_proof: credentials.workload_proof,
                    encryption_key_scope: credentials.encryption_key_scope,
                    variables: BTreeMap::new(),
                    command: dispatch_request.command,
                    resolved_branch_scope,
                },
                Some(loaded),
            )
            .map(|_| ())
            .map_err(|error| CallActivityRuntimeError::Dispatch(error.to_string()))
    }

    fn cancel_child_workflow(
        &self,
        request: &ChildWorkflowCancelRequest,
    ) -> Result<(), CallActivityRuntimeError> {
        let loaded = self
            .engine
            .store()
            .load(&request.tenant_id, &request.child_instance_id)?;
        let (workflow_type, workflow_version) = instance_workflow_identity(&loaded)?;
        let definition = WorkflowDefinitionProviderPort::resolve(
            &*self.definitions,
            &request.tenant_id,
            &workflow_type,
            &workflow_version,
        )
        .map_err(|error| CallActivityRuntimeError::Dispatch(error.to_string()))?;
        let dispatch_request = BoundaryDispatchRequest {
            tenant_id: request.tenant_id.clone(),
            instance_id: request.child_instance_id.clone(),
            command_id: request.command_id.clone(),
            idempotency_key: request.idempotency_key.clone(),
            correlation_id: request.correlation_id.clone(),
            command: Command::CancelWorkflow {
                reason: request.reason.clone(),
                occurred_at_epoch_ms: request.occurred_at_epoch_ms,
            },
            source: bpmp_engine::BoundaryDispatchSource::Timer,
            occurred_at_epoch_ms: request.occurred_at_epoch_ms,
            workflow_type,
            workflow_version,
            authorization_context_ref: None,
        };
        let credentials = self
            .credentials
            .resolve(&dispatch_request)
            .map_err(|error| CallActivityRuntimeError::Dispatch(error.to_string()))?;
        let events: Vec<_> = loaded.events.iter().map(|event| event.event.clone()).collect();
        let state = rehydrate(
            loaded.snapshot.as_ref().map(|snapshot| snapshot.state.clone()),
            &events,
        );
        let resolved_branch_scope = if let Some(branch_id) = state.resource_branch_id {
            let resolver = self.branch_scope_resolver.as_ref().ok_or_else(|| {
                CallActivityRuntimeError::Dispatch("branch scope resolver is unavailable".into())
            })?;
            Some(
                resolver
                    .resolve(
                        &request.tenant_id,
                        &branch_id,
                        &request.command_id,
                        &credentials.workload_proof,
                    )
                    .map_err(CallActivityRuntimeError::Dispatch)?,
            )
        } else {
            None
        };
        self.engine
            .handle_preloaded(
                &definition,
                AuthorizedCommand {
                    tenant_id: request.tenant_id.clone(),
                    instance_id: request.child_instance_id.clone(),
                    command_id: request.command_id.clone(),
                    idempotency_key: request.idempotency_key.clone(),
                    correlation_id: request.correlation_id.clone(),
                    evaluated_at_epoch_ms: request.occurred_at_epoch_ms,
                    actor_proof: credentials.actor_proof,
                    actor_proof_kind: ActorProofKind::SignedInternalContext,
                    workload_proof: credentials.workload_proof,
                    encryption_key_scope: credentials.encryption_key_scope,
                    variables: BTreeMap::new(),
                    command: dispatch_request.command,
                    resolved_branch_scope,
                },
                Some(loaded),
            )
            .map(|_| ())
            .map_err(|error| CallActivityRuntimeError::Dispatch(error.to_string()))
    }
}

fn instance_workflow_identity(
    loaded: &LoadedInstance,
) -> Result<(WorkflowType, WorkflowVersion), CallActivityRuntimeError> {
    if let Some(snapshot) = &loaded.snapshot {
        return Ok((
            snapshot.workflow_type.clone(),
            snapshot.workflow_version.clone(),
        ));
    }
    if let Some(first) = loaded.events.first() {
        return Ok((
            first.metadata.workflow_type.clone(),
            first.metadata.workflow_version.clone(),
        ));
    }
    Err(CallActivityRuntimeError::Dispatch(
        "target workflow instance does not exist".into(),
    ))
}

struct RaftCompensationStore<C> {
    raft_store: Arc<RaftWorkflowStore<C>>,
    registry: Arc<RuntimeRegistry>,
}

impl<C: bpmp_payload_crypto::PayloadCryptoPort + 'static> CompensationStorePort
    for RaftCompensationStore<C>
{
    fn pending_entries(
        &self,
        tenant_id: &str,
        instance_id: &str,
        limit: usize,
    ) -> Result<Vec<bpmp_governance_domain::CompensationLedgerEntry>, CompensationRuntimeError> {
        let tenant =
            TenantId::new(tenant_id).map_err(|_| CompensationRuntimeError::InvalidScope)?;
        let instance =
            InstanceId::new(instance_id).map_err(|_| CompensationRuntimeError::InvalidScope)?;
        self.raft_store
            .local_store()
            .load_pending_compensation_entries(&tenant, &instance, limit)
            .map_err(|error| CompensationRuntimeError::Store(error.to_string()))
    }

    fn mark_compensated(
        &self,
        entry: &bpmp_governance_domain::CompensationLedgerEntry,
        completed_at_epoch_ms: u64,
    ) -> Result<(), CompensationRuntimeError> {
        let tenant = TenantId::new(entry.tenant_id.clone())
            .map_err(|_| CompensationRuntimeError::InvalidScope)?;
        let instance = InstanceId::new(entry.instance_id.clone())
            .map_err(|_| CompensationRuntimeError::InvalidScope)?;
        let loaded = self
            .raft_store
            .load(&tenant, &instance)
            .map_err(|error| CompensationRuntimeError::Store(error.to_string()))?;
        let (workflow_type, workflow_version) = instance_workflow_identity(&loaded)
            .map_err(|error| CompensationRuntimeError::Store(error.to_string()))?;
        let config = ConfigurationProviderPort::resolve(
            &*self.registry,
            &ConfigurationLookup {
                tenant_id: tenant,
                workflow_type,
                workflow_version,
            },
        )
        .map_err(|error| CompensationRuntimeError::Store(error.to_string()))?;
        let mut updated = entry.clone();
        updated.ledger_sequence = updated.ledger_sequence.saturating_add(1);
        updated.status = bpmp_governance_domain::CompensationStatus::Compensated;
        updated.updated_at_epoch_ms = completed_at_epoch_ms;
        let command_id = CommandId::new(format!(
            "compensate:{}:{}",
            updated.ledger_entry_id, updated.ledger_sequence
        ))
        .map_err(|error| CompensationRuntimeError::Store(error.to_string()))?;
        let scope = format!(
            "compensation/{}/{}/{}",
            updated.tenant_id, updated.ledger_entry_id, updated.ledger_sequence
        )
        .into_bytes();
        let batch = self
            .raft_store
            .local_store()
            .prepare_compensation_ledger_batch(
                &updated,
                &config.engine.event_payload_key_scope,
                &command_id,
                scope,
            )
            .map_err(|error| CompensationRuntimeError::Store(error.to_string()))?;
        let response = self
            .raft_store
            .propose_prepared(batch)
            .map_err(|error| CompensationRuntimeError::Store(error.to_string()))?;
        match response.outcome {
            bpmp_raft_state_machine::ApplyOutcome::Applied
            | bpmp_raft_state_machine::ApplyOutcome::Duplicate => Ok(()),
            bpmp_raft_state_machine::ApplyOutcome::PreconditionFailed { .. } => Err(
                CompensationRuntimeError::Store("compensation ledger precondition failed".into()),
            ),
            bpmp_raft_state_machine::ApplyOutcome::Rejected { reason } => {
                Err(CompensationRuntimeError::Store(reason))
            }
        }
    }
}

struct WasmCompensationExecutor<S> {
    wasm: Arc<ConfiguredWasmExecutor<S>>,
    store: Arc<S>,
}

impl<S: WorkflowStorePort> CompensationExecutorPort for WasmCompensationExecutor<S> {
    fn compensate(
        &self,
        entry: &bpmp_governance_domain::CompensationLedgerEntry,
    ) -> Result<(), CompensationRuntimeError> {
        let tenant = TenantId::new(entry.tenant_id.clone())
            .map_err(|_| CompensationRuntimeError::InvalidScope)?;
        let instance = InstanceId::new(entry.instance_id.clone())
            .map_err(|_| CompensationRuntimeError::InvalidScope)?;
        let loaded = self
            .store
            .load(&tenant, &instance)
            .map_err(|error| CompensationRuntimeError::Store(error.to_string()))?;
        let (workflow_type, workflow_version) = instance_workflow_identity(&loaded)
            .map_err(|error| CompensationRuntimeError::Store(error.to_string()))?;
        let activation = LocalTaskActivation {
            cursor: entry.effect_sequence,
            event_id: entry.ledger_entry_id.clone(),
            event_sequence: entry.ledger_sequence,
            tenant_id: tenant,
            instance_id: entry.instance_id.clone(),
            workflow_type,
            workflow_version,
            node_id: bpmp_domain_core::NodeId::new(entry.handler_ref.clone())
                .map_err(|error| CompensationRuntimeError::Execution(error.to_string()))?,
            kind: LocalTaskKind::Service,
            task_type: entry.handler_ref.clone(),
            implementation_ref: entry.handler_ref.clone(),
            implementation_version: String::new(),
            occurred_at_epoch_ms: entry.updated_at_epoch_ms,
            correlation_id: CorrelationId::new(entry.idempotency_key.clone())
                .map_err(|error| CompensationRuntimeError::Execution(error.to_string()))?,
            config_version: ConfigVersion::new("compensation")
                .map_err(|error| CompensationRuntimeError::Execution(error.to_string()))?,
            policy_version: PolicyVersion::new("compensation")
                .map_err(|error| CompensationRuntimeError::Execution(error.to_string()))?,
        };
        match self
            .wasm
            .execute(&activation)
            .map_err(|error| CompensationRuntimeError::Execution(error.to_string()))?
        {
            LocalTaskExecutionOutcome::Completed { .. } => Ok(()),
            LocalTaskExecutionOutcome::NotHandled => Err(CompensationRuntimeError::Execution(
                format!("no local compensation handler bound for {}", entry.handler_ref),
            )),
        }
    }
}

struct RemoteTaskDeadLetterReplayExecutor<C> {
    store: Arc<RaftWorkflowStore<C>>,
}

impl<C: bpmp_payload_crypto::PayloadCryptoPort + 'static> DeadLetterReplayExecutorPort
    for RemoteTaskDeadLetterReplayExecutor<C>
{
    fn replay_node(
        &self,
        replay_id: &str,
        entry: &DeadLetterEntry,
    ) -> Result<(), DeadLetterReplayError> {
        let instance = InstanceId::new(entry.instance_id.clone())
            .map_err(|error| DeadLetterReplayError::Execution(error.to_string()))?;
        let loaded = self
            .store
            .load(&entry.tenant_id, &instance)
            .map_err(|error| DeadLetterReplayError::Store(error.to_string()))?;
        let (workflow_type, workflow_version) = instance_workflow_identity(&loaded)
            .map_err(|error| DeadLetterReplayError::Execution(error.to_string()))?;
        let activation = LocalTaskActivation {
            cursor: u64::from(entry.attempt_count),
            event_id: format!("replay:{replay_id}:{}", entry.original_event_id),
            event_sequence: u64::from(entry.attempt_count),
            tenant_id: entry.tenant_id.clone(),
            instance_id: entry.instance_id.clone(),
            workflow_type,
            workflow_version,
            node_id: entry.failed_node_id.clone(),
            kind: LocalTaskKind::Service,
            task_type: entry.failed_node_id.as_str().to_owned(),
            implementation_ref: entry.payload_reference.clone(),
            implementation_version: String::new(),
            occurred_at_epoch_ms: 1,
            correlation_id: CorrelationId::new(format!("replay:{replay_id}"))
                .map_err(|error| DeadLetterReplayError::Execution(error.to_string()))?,
            config_version: ConfigVersion::new("replay")
                .map_err(|error| DeadLetterReplayError::Execution(error.to_string()))?,
            policy_version: PolicyVersion::new("replay")
                .map_err(|error| DeadLetterReplayError::Execution(error.to_string()))?,
        };
        bpmp_engine::RemoteTaskIngressPort::enqueue_remote_task(&*self.store, &activation)
            .map(|_| ())
            .map_err(|error| DeadLetterReplayError::Execution(error.to_string()))
    }
}

async fn shutdown() {
    if let Err(error) = signal::ctrl_c().await {
        warn!(%error, "install shutdown signal");
    }
}

fn init_tracing() {
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .finish();
    let _ = tracing::subscriber::set_global_default(subscriber);
}

pub(crate) type ConfigurationResolverClient =
    configurationv1::configuration_resolver_service_client::ConfigurationResolverServiceClient<
        Channel,
    >;

pub(crate) async fn connect_configuration_resolver(
    config: &RuntimeConfig,
    resolver: &ConfigurationResolverConfig,
) -> Result<ConfigurationResolverClient> {
    let certificate = fs::read(&config.tls.server_certificate)?;
    let private_key = fs::read(&config.tls.server_private_key)?;
    let ca = fs::read(&config.tls.client_ca)?;
    let endpoint = Endpoint::from_shared(resolver.endpoint.clone())?
        .connect_timeout(Duration::from_millis(resolver.timeout_ms))
        .timeout(Duration::from_millis(resolver.timeout_ms))
        .tls_config(
            ClientTlsConfig::new()
                .domain_name(resolver.tls_domain.clone())
                .ca_certificate(Certificate::from_pem(ca))
                .identity(Identity::from_pem(certificate, private_key)),
        )?;
    let mut last_error = None;
    let mut channel = None;
    for attempt in 1..=resolver.max_attempts {
        match endpoint.clone().connect().await {
            Ok(connected) => {
                channel = Some(connected);
                break;
            }
            Err(error) => {
                last_error = Some(error);
                if attempt < resolver.max_attempts {
                    tokio::time::sleep(Duration::from_millis(resolver.retry_delay_ms)).await;
                }
            }
        }
    }
    let channel = channel.with_context(|| {
        format!(
            "connect configuration resolver after {} attempts: {}",
            resolver.max_attempts,
            last_error.map_or_else(|| "unknown error".to_owned(), |error| error.to_string())
        )
    })?;
    Ok(ConfigurationResolverClient::new(channel)
        .max_decoding_message_size(resolver.max_decoding_bytes)
        .max_encoding_message_size(resolver.max_encoding_bytes))
}

fn configuration_consumer(config: &KafkaConfig) -> Result<StreamConsumer> {
    let mut client = ClientConfig::new();
    client
        .set("bootstrap.servers", config.brokers.join(","))
        .set("group.id", &config.consumer_groups.configuration_reloader)
        .set("client.id", &config.client_id)
        .set("enable.auto.commit", "false")
        .set("enable.auto.offset.store", "false")
        .set("auto.offset.reset", "earliest")
        .set(
            "session.timeout.ms",
            config.consumer_session_timeout_ms.to_string(),
        )
        .set(
            "fetch.message.max.bytes",
            config.max_message_bytes.to_string(),
        );
    apply_kafka_security(&mut client, config);
    Ok(client.create()?)
}

async fn run_configuration_reloader(
    consumer: StreamConsumer,
    mut client: ConfigurationResolverClient,
    resolver: ConfigurationResolverConfig,
    registry: Arc<RuntimeRegistry>,
    gate: RuntimeSafePointGate,
    worker_handles: RuntimeWorkerPolicyHandles,
) -> Result<()> {
    loop {
        let message = consumer.recv().await?;
        let payload = message
            .payload()
            .context("configuration publication has no payload")?;
        let event = configurationv1::ConfigurationPublicationEvent::decode(payload)
            .context("decode configuration publication")?;
        let changed = reconcile_configuration_event(
            &event,
            &mut client,
            &resolver,
            &registry,
            &gate,
            &worker_handles,
        )
        .await?;
        consumer.commit_message(&message, CommitMode::Sync)?;
        info!(
            event_id = event.event_id,
            event_sequence = event.event_sequence,
            changed,
            "applied configuration publication at engine safe point"
        );
    }
}

#[allow(clippy::too_many_lines)]
async fn reconcile_configuration_event(
    event: &configurationv1::ConfigurationPublicationEvent,
    client: &mut ConfigurationResolverClient,
    resolver: &ConfigurationResolverConfig,
    registry: &RuntimeRegistry,
    gate: &RuntimeSafePointGate,
    worker_handles: &RuntimeWorkerPolicyHandles,
) -> Result<usize> {
    validate_configuration_event(event)?;
    let owner = configurationv1::ConfigurationOwner::try_from(event.owner)?;
    if !matches!(
        owner,
        configurationv1::ConfigurationOwner::Engine
            | configurationv1::ConfigurationOwner::Governance
    ) {
        return Ok(0);
    }
    let scope = event
        .scope
        .as_ref()
        .context("configuration publication has no scope")?;
    let scope_kind = configurationv1::ConfigurationScopeType::try_from(scope.r#type)?;
    let domain_scope_kind = match scope_kind {
        configurationv1::ConfigurationScopeType::Platform => ScopeKind::Platform,
        configurationv1::ConfigurationScopeType::Environment => ScopeKind::Environment,
        configurationv1::ConfigurationScopeType::Tenant => ScopeKind::Tenant,
        configurationv1::ConfigurationScopeType::WorkflowType => ScopeKind::WorkflowType,
        configurationv1::ConfigurationScopeType::WorkflowVersion => ScopeKind::WorkflowVersion,
        configurationv1::ConfigurationScopeType::ApprovedInstanceOverride => {
            ScopeKind::ApprovedInstanceOverride
        }
        configurationv1::ConfigurationScopeType::Unspecified => {
            anyhow::bail!("configuration publication scope is unspecified")
        }
    };
    let candidates = registry
        .installed_scopes()?
        .into_iter()
        .filter(|candidate| {
            configuration_publication_matches_scope(
                candidate,
                &event.tenant_id,
                domain_scope_kind,
                &scope.reference,
                &resolver.platform_reference,
                &resolver.environment_reference,
            )
        })
        .collect::<Vec<_>>();
    if configurationv1::ConfigurationPublicationKind::try_from(event.kind)?
        == configurationv1::ConfigurationPublicationKind::Retired
    {
        return gate.with_safe_point(|safe_point| match owner {
            configurationv1::ConfigurationOwner::Engine => registry
                .retire_configurations(candidates, safe_point)
                .map_err(Into::into),
            configurationv1::ConfigurationOwner::Governance => registry
                .retire_governance_policies(candidates, safe_point)
                .map_err(Into::into),
            _ => unreachable!("owner was filtered above"),
        })?;
    }
    let mut engine_updates = Vec::with_capacity(candidates.len());
    let mut governance_updates = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        let response = client
            .resolve_configuration(configurationv1::ResolveConfigurationRequest {
                tenant_id: candidate.tenant_id.as_str().to_owned(),
                workflow_type: candidate.workflow_type.as_str().to_owned(),
                workflow_version: candidate.workflow_version.as_str().to_owned(),
                platform_reference: resolver.platform_reference.clone(),
                environment_reference: resolver.environment_reference.clone(),
                instance_id: String::new(),
                owner: owner as i32,
                config_version: String::new(),
                policy_version: String::new(),
            })
            .await
            .context("resolve hot configuration snapshot")?
            .into_inner();
        let snapshot = response
            .snapshot
            .context("configuration resolver returned no hot snapshot")?;
        if snapshot.config_id == event.profile_id && snapshot.ordinal < event.ordinal {
            anyhow::bail!("configuration resolver returned a stale publication ordinal");
        }
        match owner {
            configurationv1::ConfigurationOwner::Engine => {
                engine_updates.push(RuntimeConfigurationUpdate {
                    tenant_id: candidate.tenant_id,
                    workflow_type: candidate.workflow_type,
                    workflow_version: candidate.workflow_version,
                    configuration: configuration_snapshot_from_proto(snapshot)?,
                });
            }
            configurationv1::ConfigurationOwner::Governance => {
                let (policy, config_version, policy_version) =
                    governance_policy_from_proto(snapshot)?;
                governance_updates.push(RuntimeGovernancePolicyUpdate {
                    tenant_id: candidate.tenant_id,
                    workflow_type: candidate.workflow_type,
                    workflow_version: candidate.workflow_version,
                    policy,
                    config_version,
                    policy_version,
                });
            }
            _ => unreachable!("owner was filtered above"),
        }
    }
    let runtime_worker_policy =
        common_runtime_worker_policy_after_updates(registry, &engine_updates)?;
    gate.with_safe_point(|safe_point| -> Result<usize> {
        match owner {
            configurationv1::ConfigurationOwner::Engine => {
                let changed = registry.replace_configurations(engine_updates, safe_point)?;
                if let Some((boundary, workers)) = runtime_worker_policy {
                    worker_handles.replace(boundary, workers)?;
                }
                Ok(changed)
            }
            configurationv1::ConfigurationOwner::Governance => registry
                .replace_governance_policies(governance_updates, safe_point)
                .map_err(Into::into),
            _ => unreachable!("owner was filtered above"),
        }
    })?
}

fn validate_configuration_event(
    event: &configurationv1::ConfigurationPublicationEvent,
) -> Result<()> {
    if event.schema_version != 1
        || event.event_id.trim().is_empty()
        || event.event_sequence == 0
        || event.tenant_id.trim().is_empty()
        || event.profile_id.trim().is_empty()
        || event.version_id.trim().is_empty()
        || event.config_version.trim().is_empty()
        || event.policy_version.trim().is_empty()
        || event.ordinal == 0
        || event.content_hash.len() != 32
        || event.occurred_at_epoch_ms == 0
        || configurationv1::ConfigurationPublicationKind::try_from(event.kind)?
            == configurationv1::ConfigurationPublicationKind::Unspecified
    {
        anyhow::bail!("configuration publication metadata is invalid");
    }
    Ok(())
}

#[allow(clippy::too_many_lines)]
async fn load_runtime_registry(config: &RuntimeConfig) -> Result<RuntimeRegistry> {
    let verifier = Ed25519Verifier::from_bytes(&read_exact_32(&config.wir.verification_key)?)?;
    let mut definitions = BTreeMap::new();
    for path in &config.wir.artifacts {
        let bytes =
            fs::read(path).with_context(|| format!("read WIR artifact {}", path.display()))?;
        let definition = WirLoader::load(&bytes, &verifier)
            .with_context(|| format!("load WIR artifact {}", path.display()))?;
        let artifact_sha256: [u8; 32] = Sha256::digest(&bytes).into();
        definitions.insert(
            (
                definition.tenant_id.clone(),
                definition.workflow_type.clone(),
                definition.workflow_version.clone(),
            ),
            (definition, artifact_sha256),
        );
    }
    let registry = RuntimeRegistry::default();
    if let Some(resolver) = &config.configuration_resolver {
        let mut client = connect_configuration_resolver(config, resolver).await?;
        while let Some((
            (tenant_id, workflow_type, workflow_version),
            (definition, artifact_sha256),
        )) = definitions.pop_first()
        {
            let response = client
                .resolve_configuration(configurationv1::ResolveConfigurationRequest {
                    tenant_id: tenant_id.as_str().to_owned(),
                    workflow_type: workflow_type.as_str().to_owned(),
                    workflow_version: workflow_version.as_str().to_owned(),
                    platform_reference: resolver.platform_reference.clone(),
                    environment_reference: resolver.environment_reference.clone(),
                    instance_id: String::new(),
                    owner: configurationv1::ConfigurationOwner::Engine as i32,
                    config_version: String::new(),
                    policy_version: String::new(),
                })
                .await
                .context("resolve published runtime configuration")?
                .into_inner();
            let snapshot = response
                .snapshot
                .context("configuration resolver returned no snapshot")?;
            registry.install_verified(
                definition,
                configuration_snapshot_from_proto(snapshot)?,
                artifact_sha256,
            )?;
            let response = client
                .resolve_configuration(configurationv1::ResolveConfigurationRequest {
                    tenant_id: tenant_id.as_str().to_owned(),
                    workflow_type: workflow_type.as_str().to_owned(),
                    workflow_version: workflow_version.as_str().to_owned(),
                    platform_reference: resolver.platform_reference.clone(),
                    environment_reference: resolver.environment_reference.clone(),
                    instance_id: String::new(),
                    owner: configurationv1::ConfigurationOwner::Governance as i32,
                    config_version: String::new(),
                    policy_version: String::new(),
                })
                .await
                .context("resolve published governance policy")?
                .into_inner();
            let governance = response
                .snapshot
                .context("configuration resolver returned no governance snapshot")?;
            let (policy, config_version, policy_version) =
                governance_policy_from_proto(governance)?;
            registry.install_governance_policy(RuntimeGovernancePolicyUpdate {
                tenant_id,
                workflow_type,
                workflow_version,
                policy,
                config_version,
                policy_version,
            })?;
        }
    } else {
        for path in &config.wir.configurations {
            let published: PublishedConfiguration = read_json(path)?;
            let scope = (
                TenantId::new(published.tenant_id)?,
                WorkflowType::new(published.workflow_type)?,
                WorkflowVersion::new(published.workflow_version)?,
            );
            let (definition, artifact_sha256) = definitions
                .remove(&scope)
                .with_context(|| format!("configuration {} has no matching WIR", path.display()))?;
            registry.install_verified(
                definition,
                published.snapshot.into_domain()?,
                artifact_sha256,
            )?;
        }
    }
    if !definitions.is_empty() {
        anyhow::bail!("one or more WIR artifacts have no matching published configuration");
    }
    Ok(registry)
}

#[allow(clippy::too_many_lines)]
pub(crate) fn configuration_snapshot_from_proto(
    snapshot: configurationv1::ResolvedConfigurationSnapshot,
) -> Result<ResolvedConfigSnapshot> {
    if configurationv1::ConfigurationOwner::try_from(snapshot.owner)?
        != configurationv1::ConfigurationOwner::Engine
        || snapshot.ordinal == 0
    {
        anyhow::bail!("configuration snapshot owner or ordinal is invalid");
    }
    let hash: [u8; 32] = snapshot
        .content_hash
        .try_into()
        .map_err(|_| anyhow::anyhow!("configuration content hash must contain 32 bytes"))?;
    let scopes = snapshot
        .resolved_scopes
        .into_iter()
        .map(|scope| {
            let kind = match configurationv1::ConfigurationScopeType::try_from(scope.r#type)? {
                configurationv1::ConfigurationScopeType::Platform => ScopeKind::Platform,
                configurationv1::ConfigurationScopeType::Environment => ScopeKind::Environment,
                configurationv1::ConfigurationScopeType::Tenant => ScopeKind::Tenant,
                configurationv1::ConfigurationScopeType::WorkflowType => ScopeKind::WorkflowType,
                configurationv1::ConfigurationScopeType::WorkflowVersion => {
                    ScopeKind::WorkflowVersion
                }
                configurationv1::ConfigurationScopeType::ApprovedInstanceOverride => {
                    ScopeKind::ApprovedInstanceOverride
                }
                configurationv1::ConfigurationScopeType::Unspecified => {
                    anyhow::bail!("configuration scope type is unspecified")
                }
            };
            ConfigurationScope::new(kind, scope.reference).map_err(Into::into)
        })
        .collect::<Result<Vec<_>>>()?;
    let engine = snapshot
        .engine
        .context("configuration resolver returned no engine policy")?;
    let retry = engine
        .optimistic_conflict_retry
        .context("configuration resolver returned no retry policy")?;
    let wasm = engine
        .local_wasm
        .context("configuration resolver returned no local WASM policy")?;
    let boundary = engine
        .boundary_runtime
        .context("configuration resolver returned no boundary policy")?;
    let workers = engine
        .workers
        .context("configuration resolver returned no engine worker policy")?;
    let outbox_retry = workers
        .outbox_retry
        .context("configuration resolver returned no outbox retry policy")?;
    let local_task_retry = workers
        .local_task_retry
        .context("configuration resolver returned no local task retry policy")?;
    let remote = workers
        .remote
        .context("configuration resolver returned no remote worker policy")?;
    ResolvedConfigSnapshot::new(
        ConfigId::new(snapshot.config_id)?,
        ConfigVersion::new(snapshot.config_version)?,
        PolicyVersion::new(snapshot.policy_version)?,
        snapshot.schema_version,
        scopes,
        hash,
        EnginePolicy {
            snapshot_interval_events: engine.snapshot_interval_events,
            max_events_per_decision: engine.max_events_per_decision,
            max_loop_iterations: if engine.max_loop_iterations == 0 {
                DEFAULT_MAX_LOOP_ITERATIONS
            } else {
                engine.max_loop_iterations
            },
            max_expression_eval_steps: if engine.max_expression_eval_steps == 0 {
                DEFAULT_MAX_EXPRESSION_EVAL_STEPS
            } else {
                engine.max_expression_eval_steps
            },
            history_level: history_level_from_proto(engine.history_level),
            max_multi_instance_cardinality: engine.max_multi_instance_cardinality,
            default_multi_instance_parallelism: engine.default_multi_instance_parallelism,
            command_timeout_ms: engine.command_timeout_ms,
            optimistic_conflict_retry: RetryPolicy {
                max_attempts: retry.max_attempts,
                initial_backoff_ms: retry.initial_backoff_ms,
                max_backoff_ms: retry.max_backoff_ms,
                multiplier_millis: retry.multiplier_millis,
            },
            local_wasm: LocalWasmPolicy {
                max_module_bytes: wasm.max_module_bytes,
                max_input_bytes: wasm.max_input_bytes,
                max_output_bytes: wasm.max_output_bytes,
                max_memory_bytes: wasm.max_memory_bytes,
                max_wasm_stack_bytes: wasm.max_wasm_stack_bytes,
                max_table_elements: wasm.max_table_elements,
                max_instances: wasm.max_instances,
                max_tables: wasm.max_tables,
                max_memories: wasm.max_memories,
                fuel: wasm.fuel,
            },
            event_payload_key_scope: KeyScope::new(engine.event_payload_key_scope)?,
            authorization_audit_key_scope: KeyScope::new(engine.authorization_audit_key_scope)?,
            boundary_runtime: BoundaryRuntimePolicy {
                projection_batch_size: boundary.projection_batch_size,
                dispatch_batch_size: boundary.dispatch_batch_size,
                max_dispatch_attempts: boundary.max_dispatch_attempts,
                retry_delay_ms: boundary.retry_delay_ms,
                lease_duration_ms: boundary.lease_duration_ms,
                max_timer_horizon_ms: boundary.max_timer_horizon_ms,
                max_expression_bytes: boundary.max_expression_bytes,
                worker_id: boundary.worker_id,
                max_signal_id_bytes: boundary.max_signal_id_bytes,
                max_reference_bytes: boundary.max_reference_bytes,
                max_subscriptions_per_instance: boundary.max_subscriptions_per_instance,
                max_signal_broadcast_targets: if boundary.max_signal_broadcast_targets == 0 {
                    DEFAULT_MAX_SIGNAL_BROADCAST_TARGETS
                } else {
                    boundary.max_signal_broadcast_targets
                },
            },
            workers: EngineWorkerPolicy {
                poll_interval_ms: workers.poll_interval_ms,
                outbox_batch_size: workers.outbox_batch_size,
                outbox_retry: RetryPolicy {
                    max_attempts: outbox_retry.max_attempts,
                    initial_backoff_ms: outbox_retry.initial_backoff_ms,
                    max_backoff_ms: outbox_retry.max_backoff_ms,
                    multiplier_millis: outbox_retry.multiplier_millis,
                },
                local_task_batch_size: workers.local_task_batch_size,
                local_task_retry: RetryPolicy {
                    max_attempts: local_task_retry.max_attempts,
                    initial_backoff_ms: local_task_retry.initial_backoff_ms,
                    max_backoff_ms: local_task_retry.max_backoff_ms,
                    multiplier_millis: local_task_retry.multiplier_millis,
                },
                remote: remote_worker_policy_from_proto(remote),
            },
        },
    )
    .map_err(Into::into)
}

const fn remote_worker_policy_from_proto(
    value: configurationv1::RemoteWorkerPolicy,
) -> RemoteWorkerPolicy {
    RemoteWorkerPolicy {
        dispatch_batch_size: value.dispatch_batch_size,
        max_workers: value.max_workers,
        max_credit_per_worker: value.max_credit_per_worker,
        max_capabilities_per_worker: value.max_capabilities_per_worker,
        lease_duration_ms: value.lease_duration_ms,
        heartbeat_timeout_ms: value.heartbeat_timeout_ms,
        max_identifier_bytes: value.max_identifier_bytes,
        max_protocol_version_bytes: value.max_protocol_version_bytes,
        stream_channel_capacity: value.stream_channel_capacity,
        max_input_bytes: value.max_input_bytes,
        max_output_bytes: value.max_output_bytes,
        max_attempts: value.max_attempts,
        retry_delay_ms: value.retry_delay_ms,
    }
}

pub(crate) fn governance_policy_from_proto(
    snapshot: configurationv1::ResolvedConfigurationSnapshot,
) -> Result<(GovernancePolicy, ConfigVersion, PolicyVersion)> {
    if configurationv1::ConfigurationOwner::try_from(snapshot.owner)?
        != configurationv1::ConfigurationOwner::Governance
        || snapshot.ordinal == 0
    {
        anyhow::bail!("governance configuration owner or ordinal is invalid");
    }
    let governance = snapshot
        .governance
        .context("configuration resolver returned no governance policy")?;
    let approval_public_keys = governance
        .approval_keys
        .into_iter()
        .filter(|key| key.enabled)
        .map(|key| {
            let bytes = key
                .ed25519_public_key
                .try_into()
                .map_err(|_| anyhow::anyhow!("governance approval key must contain 32 bytes"))?;
            if key.key_id.trim().is_empty() {
                anyhow::bail!("governance approval key id is empty");
            }
            Ok((key.key_id, bytes))
        })
        .collect::<Result<BTreeMap<_, _>>>()?;
    let policy = GovernancePolicy {
        abort_capability: governance.abort_capability,
        accepted_auth_assurance: governance.accepted_auth_assurance.into_iter().collect(),
        approval_public_keys,
        required_approver_count: u16::try_from(governance.required_approver_count)
            .context("governance approver count exceeds u16")?,
        max_proof_age_ms: governance.fresh_authentication_max_age_ms,
        max_approval_ttl_ms: governance.approval_ttl_ms,
        max_pending_ledger_entries: governance.max_pending_compensations,
    };
    policy
        .validate()
        .map_err(|error| anyhow::anyhow!("invalid governance policy: {error}"))?;
    Ok((
        policy,
        ConfigVersion::new(snapshot.config_version)?,
        PolicyVersion::new(snapshot.policy_version)?,
    ))
}

fn load_authorization(
    config: &RuntimeConfig,
    store: &RocksDbWorkflowStore<AesGcmPayloadCrypto<Arc<dyn DataKeyResolverPort>>>,
) -> Result<EmbeddedAuthorizationProvider> {
    let actor_keys = load_keyring(&config.authorization.actor_keys)?;
    let workload_keys = load_keyring(&config.authorization.workload_keys)?;
    let policy_keys = load_keyring(&config.authorization.policy_keys)?;
    let proof_limits = AuthorizationProofLimits::new(
        config.authorization.max_proof_bytes,
        config.authorization.max_roles,
        config.authorization.max_capabilities,
    )?;
    let policy_limits = AuthorizationArtifactLimits::new(
        config.authorization.max_policy_bytes,
        config.authorization.max_policy_grants,
    )?;
    let policies = VerifiedAuthorizationStore::new(policy_keys, policy_limits);
    store.visit_authorization_policy_bundles(|raw| {
        policies
            .install_signed_bundle(raw)
            .map_err(|error| StoreError::CorruptData(error.to_string()))?;
        Ok(())
    })?;
    for path in &config.authorization.policy_bundles {
        let bytes =
            fs::read(path).with_context(|| format!("read policy bundle {}", path.display()))?;
        let bundle = policies
            .verify_signed_bundle(&bytes)
            .with_context(|| format!("verify policy bundle {}", path.display()))?;
        if policies.has_bundle(&bundle.tenant_id)? {
            continue;
        }
        policies
            .install_signed_bundle_durably(&bytes, |verified, raw| {
                store
                    .persist_verified_authorization_bundle(verified, raw)
                    .map_err(|error| error.to_string())
            })
            .with_context(|| format!("install policy bundle {}", path.display()))?;
    }
    let algorithms = config
        .authorization
        .jwt_algorithms
        .iter()
        .map(|value| match value.as_str() {
            "RS256" => Ok(Algorithm::RS256),
            "EdDSA" => Ok(Algorithm::EdDSA),
            _ => anyhow::bail!("unsupported JWT algorithm {value}"),
        })
        .collect::<Result<Vec<_>>>()?;
    let jwt = JwtIdentityVerifier::new(
        JwtVerificationConfig {
            issuers: config
                .authorization
                .jwt_issuers
                .iter()
                .cloned()
                .collect::<BTreeSet<_>>(),
            audiences: config
                .authorization
                .jwt_audiences
                .iter()
                .cloned()
                .collect::<BTreeSet<_>>(),
            allowed_algorithms: algorithms,
            max_token_bytes: config.authorization.max_proof_bytes,
            max_jwks_keys: config.authorization.max_jwks_keys,
            max_roles: config.authorization.max_roles,
            max_capabilities: config.authorization.max_capabilities,
            clock_skew_seconds: config.authorization.clock_skew_seconds,
        },
        &fs::read(&config.authorization.jwks)?,
    )?;
    Ok(
        EmbeddedAuthorizationProvider::new(actor_keys, workload_keys, proof_limits, policies)
            .with_jwt_verifier(jwt),
    )
}

fn load_keyring(keys: &[VerificationKeyConfig]) -> Result<AuthorizationKeyring> {
    let mut keyring = AuthorizationKeyring::new();
    for key in keys {
        keyring.insert(key.key_id.clone(), &read_exact_32(&key.path)?)?;
    }
    Ok(keyring)
}

fn read_exact_32(path: &Path) -> Result<[u8; 32]> {
    fs::read(path)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("{} must contain exactly 32 bytes", path.display()))
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T> {
    serde_json::from_slice(&fs::read(path)?).with_context(|| format!("decode {}", path.display()))
}

#[derive(Clone)]
struct FileDataKeyResolver {
    current: BTreeMap<KeyScope, (String, u64)>,
    keys: BTreeMap<(KeyScope, String, u64), [u8; 32]>,
}

impl FileDataKeyResolver {
    fn load(entries: &[PayloadKeyConfig]) -> Result<Self> {
        let mut current = BTreeMap::new();
        let mut keys = BTreeMap::new();
        for entry in entries {
            let scope = KeyScope::new(entry.key_scope.clone())?;
            let key = read_exact_32(&entry.path)?;
            if keys
                .insert(
                    (scope.clone(), entry.key_version.clone(), entry.key_epoch),
                    key,
                )
                .is_some()
            {
                anyhow::bail!("duplicate payload key version for {}", scope.as_str());
            }
            match current.get(&scope) {
                Some((_, epoch)) if *epoch >= entry.key_epoch => {}
                _ => {
                    current.insert(scope, (entry.key_version.clone(), entry.key_epoch));
                }
            }
        }
        Ok(Self { current, keys })
    }
}

impl DataKeyResolverPort for FileDataKeyResolver {
    fn resolve_for_encrypt(&self, scope: &KeyScope) -> Result<ResolvedDataKey, CryptoError> {
        let (version, epoch) = self.current.get(scope).ok_or(CryptoError::KeyUnavailable)?;
        self.resolve_for_decrypt(scope, version, *epoch)
    }

    fn resolve_for_decrypt(
        &self,
        scope: &KeyScope,
        version: &str,
        epoch: u64,
    ) -> Result<ResolvedDataKey, CryptoError> {
        let bytes = self
            .keys
            .get(&(scope.clone(), version.to_owned(), epoch))
            .ok_or(CryptoError::KeyUnavailable)?;
        Ok(ResolvedDataKey {
            key_scope: scope.clone(),
            key_version: version.to_owned(),
            key_epoch: epoch,
            key_bytes: Zeroizing::new(*bytes),
        })
    }
}

impl RevocationBarrierPort for FileDataKeyResolver {
    fn revoke_through(
        &self,
        _scope: &KeyScope,
        _epoch: u64,
    ) -> Result<(), bpmp_adapter_kms::KmsError> {
        Err(bpmp_adapter_kms::KmsError::InvalidConfiguration(
            "development file keys do not support a revocation barrier",
        ))
    }
}

struct DispatchCredentialProvider {
    registry: Arc<RuntimeRegistry>,
    actor_signer: AuthorizationSigner,
    workload_signer: AuthorizationSigner,
    actor_key_id: String,
    workload_key_id: String,
    actor_id: String,
    workload_id: String,
    roles: Vec<String>,
    capabilities: Vec<String>,
    proof_ttl_ms: u64,
    limits: AuthorizationProofLimits,
}

impl DispatchCredentialProvider {
    fn load(config: &RuntimeConfig, registry: Arc<RuntimeRegistry>) -> Result<Self> {
        let dispatch = &config.authorization.internal_dispatch;
        Ok(Self {
            registry,
            actor_signer: AuthorizationSigner::from_bytes(&read_exact_32(
                &dispatch.actor_signing_key,
            )?),
            workload_signer: AuthorizationSigner::from_bytes(&read_exact_32(
                &dispatch.workload_signing_key,
            )?),
            actor_key_id: dispatch.actor_signing_key_id.clone(),
            workload_key_id: dispatch.workload_signing_key_id.clone(),
            actor_id: dispatch.actor_id.clone(),
            workload_id: dispatch.workload_id.clone(),
            roles: dispatch.roles.clone(),
            capabilities: dispatch.capabilities.clone(),
            proof_ttl_ms: dispatch.proof_ttl_ms,
            limits: AuthorizationProofLimits::new(
                config.authorization.max_proof_bytes,
                config.authorization.max_roles,
                config.authorization.max_capabilities,
            )?,
        })
    }

    fn resolve_for_workload(
        &self,
        request: &BoundaryDispatchRequest,
        workload_id: &str,
    ) -> Result<BoundaryDispatchCredentials, BoundaryRuntimeError> {
        if workload_id.trim().is_empty() {
            return Err(BoundaryRuntimeError::Dispatch(
                "dispatch workload id is empty".into(),
            ));
        }
        let expires = request
            .occurred_at_epoch_ms
            .checked_add(self.proof_ttl_ms)
            .ok_or(BoundaryRuntimeError::ClockOverflow)?;
        let actor = ActorProofCodec::seal(
            SignedActorContext {
                schema_version: AUTHORIZATION_PROOF_SCHEMA_VERSION,
                tenant_id: request.tenant_id.as_str().to_owned(),
                actor_id: self.actor_id.clone(),
                roles: self.roles.clone(),
                capabilities: self.capabilities.clone(),
                revoke_epoch: 0,
                issued_at_epoch_ms: request.occurred_at_epoch_ms,
                expires_at_epoch_ms: expires,
                audience_workload_id: workload_id.to_owned(),
                command_id: request.command_id.as_str().to_owned(),
                signing_key_id: String::new(),
                content_hash: Vec::new(),
                signature: Vec::new(),
                attributes: Vec::new(),
            },
            &self.actor_key_id,
            &self.actor_signer,
            self.limits,
        )
        .map_err(|error| BoundaryRuntimeError::Dispatch(error.to_string()))?;
        let workload = WorkloadProofCodec::seal(
            SignedWorkloadContext {
                schema_version: AUTHORIZATION_PROOF_SCHEMA_VERSION,
                tenant_id: request.tenant_id.as_str().to_owned(),
                workload_id: workload_id.to_owned(),
                command_id: request.command_id.as_str().to_owned(),
                issued_at_epoch_ms: request.occurred_at_epoch_ms,
                expires_at_epoch_ms: expires,
                signing_key_id: String::new(),
                content_hash: Vec::new(),
                signature: Vec::new(),
            },
            &self.workload_key_id,
            &self.workload_signer,
            self.limits,
        )
        .map_err(|error| BoundaryRuntimeError::Dispatch(error.to_string()))?;
        Ok(BoundaryDispatchCredentials {
            actor_proof: actor,
            workload_proof: workload,
            encryption_key_scope: ConfigurationProviderPort::resolve(
                &*self.registry,
                &ConfigurationLookup {
                    tenant_id: request.tenant_id.clone(),
                    workflow_type: request.workflow_type.clone(),
                    workflow_version: request.workflow_version.clone(),
                },
            )
            .map_err(|error| BoundaryRuntimeError::DefinitionUnavailable(error.to_string()))?
            .engine
            .event_payload_key_scope,
        })
    }

    fn resolve_scope_proof(
        &self,
        request: &BoundaryDispatchRequest,
    ) -> Result<Vec<u8>, BoundaryRuntimeError> {
        let expires = request
            .occurred_at_epoch_ms
            .checked_add(self.proof_ttl_ms)
            .ok_or(BoundaryRuntimeError::ClockOverflow)?;
        WorkloadProofCodec::seal(
            SignedWorkloadContext {
                schema_version: AUTHORIZATION_PROOF_SCHEMA_VERSION,
                tenant_id: request.tenant_id.as_str().to_owned(),
                workload_id: self.workload_id.clone(),
                command_id: request.command_id.as_str().to_owned(),
                issued_at_epoch_ms: request.occurred_at_epoch_ms,
                expires_at_epoch_ms: expires,
                signing_key_id: String::new(),
                content_hash: Vec::new(),
                signature: Vec::new(),
            },
            &self.workload_key_id,
            &self.workload_signer,
            self.limits,
        )
        .map_err(|error| BoundaryRuntimeError::Dispatch(error.to_string()))
    }
}

impl BoundaryDispatchCredentialsPort for DispatchCredentialProvider {
    fn resolve(
        &self,
        request: &BoundaryDispatchRequest,
    ) -> Result<BoundaryDispatchCredentials, BoundaryRuntimeError> {
        self.resolve_for_workload(request, &self.workload_id)
    }
}

struct KafkaPublisher {
    producer: FutureProducer,
    topic: String,
    timeout: Duration,
}

impl KafkaPublisher {
    fn new(config: &KafkaConfig) -> Result<Self> {
        let mut client = ClientConfig::new();
        client
            .set("bootstrap.servers", config.brokers.join(","))
            .set("client.id", &config.client_id)
            .set("enable.idempotence", "true")
            .set("acks", "all")
            .set(
                "max.in.flight.requests.per.connection",
                config.max_inflight.to_string(),
            )
            .set("message.max.bytes", config.max_message_bytes.to_string())
            .set("message.timeout.ms", config.message_timeout_ms.to_string());
        apply_kafka_security(&mut client, config);
        let producer = client.create()?;
        Ok(Self {
            producer,
            topic: config.topics.committed_events.clone(),
            timeout: Duration::from_millis(config.message_timeout_ms),
        })
    }
}

fn apply_kafka_security(client: &mut ClientConfig, config: &KafkaConfig) {
    client.set(
        "security.protocol",
        if config.security.protocol == "SSL" {
            "ssl"
        } else {
            "plaintext"
        },
    );
    if let Some(path) = &config.security.ca_location {
        client.set("ssl.ca.location", path.to_string_lossy());
    }
    if let Some(path) = &config.security.certificate_location {
        client.set("ssl.certificate.location", path.to_string_lossy());
    }
    if let Some(path) = &config.security.key_location {
        client.set("ssl.key.location", path.to_string_lossy());
    }
}

impl bpmp_engine::IntegrationEventPublisherPort for KafkaPublisher {
    fn publish(&self, record: &OutboxRecord) -> Result<PublishAcknowledgement, OutboxError> {
        let delivery = self.producer.send(
            FutureRecord::to(&self.topic)
                .key(&record.instance_id)
                .payload(&record.payload)
                .headers(
                    rdkafka::message::OwnedHeaders::new()
                        .insert(rdkafka::message::Header {
                            key: "bpmp-event-id",
                            value: Some(record.event_id.as_bytes()),
                        })
                        .insert(rdkafka::message::Header {
                            key: "bpmp-tenant-id",
                            value: Some(record.tenant_id.as_bytes()),
                        })
                        .insert(rdkafka::message::Header {
                            key: "x-bpmp-request-id",
                            value: Some(record.event_id.as_bytes()),
                        })
                        .insert(rdkafka::message::Header {
                            key: "x-bpmp-correlation-id",
                            value: Some(record.correlation_id.as_bytes()),
                        })
                        .insert(rdkafka::message::Header {
                            key: "x-bpmp-command-id",
                            value: Some(record.causation_command_id.as_bytes()),
                        }),
                ),
            Timeout::After(self.timeout),
        );
        match futures::executor::block_on(delivery) {
            Ok(_) => Ok(PublishAcknowledgement {
                event_id: record.event_id.clone(),
            }),
            Err((error, _)) => Err(OutboxError::BrokerUnavailable(error.to_string())),
        }
    }
}

#[derive(Clone, Copy)]
struct ThreadDelay;

impl RetryDelayPort for ThreadDelay {
    fn wait(&self, delay_ms: u64) {
        std::thread::sleep(Duration::from_millis(delay_ms));
    }
}

fn boundary_policy(config: &BoundaryWorkerConfig) -> BoundaryRuntimePolicy {
    BoundaryRuntimePolicy {
        projection_batch_size: config.projection_batch_size,
        dispatch_batch_size: config.dispatch_batch_size,
        max_dispatch_attempts: config.max_dispatch_attempts,
        retry_delay_ms: config.retry_delay_ms,
        lease_duration_ms: config.lease_duration_ms,
        max_timer_horizon_ms: config.max_timer_horizon_ms,
        max_expression_bytes: config.max_expression_bytes,
        worker_id: config.worker_id.clone(),
        max_signal_id_bytes: config.max_signal_id_bytes,
        max_reference_bytes: config.max_reference_bytes,
        max_subscriptions_per_instance: config.max_subscriptions_per_instance,
        max_signal_broadcast_targets: if config.max_signal_broadcast_targets == 0 {
            DEFAULT_MAX_SIGNAL_BROADCAST_TARGETS
        } else {
            config.max_signal_broadcast_targets
        },
    }
}

fn history_level_from_proto(value: i32) -> HistoryLevel {
    use bpmp_contracts::configuration::v1::HistoryLevel as WireHistoryLevel;
    match WireHistoryLevel::try_from(value) {
        Ok(WireHistoryLevel::None) => HistoryLevel::None,
        Ok(WireHistoryLevel::Instance) => HistoryLevel::Instance,
        Ok(WireHistoryLevel::Activity) => HistoryLevel::Activity,
        Ok(WireHistoryLevel::Audit) => HistoryLevel::Audit,
        Ok(WireHistoryLevel::Unspecified | WireHistoryLevel::Full) | Err(_) => HistoryLevel::Full,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PublishedConfiguration {
    tenant_id: String,
    workflow_type: String,
    workflow_version: String,
    snapshot: ConfigurationSnapshot,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigurationSnapshot {
    config_id: String,
    config_version: String,
    policy_version: String,
    schema_version: u32,
    content_hash_base64: String,
    scopes: Vec<ConfigurationScopeDto>,
    engine: EnginePolicyDto,
}

impl ConfigurationSnapshot {
    fn into_domain(self) -> Result<ResolvedConfigSnapshot> {
        let hash: [u8; 32] = base64::engine::general_purpose::STANDARD
            .decode(self.content_hash_base64)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("configuration content hash must contain 32 bytes"))?;
        ResolvedConfigSnapshot::new(
            ConfigId::new(self.config_id)?,
            ConfigVersion::new(self.config_version)?,
            PolicyVersion::new(self.policy_version)?,
            self.schema_version,
            self.scopes
                .into_iter()
                .map(ConfigurationScopeDto::into_domain)
                .collect::<Result<Vec<_>>>()?,
            hash,
            self.engine.into_domain()?,
        )
        .map_err(Into::into)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigurationScopeDto {
    kind: String,
    reference: String,
}

impl ConfigurationScopeDto {
    fn into_domain(self) -> Result<ConfigurationScope> {
        let kind = match self.kind.as_str() {
            "PLATFORM" => ScopeKind::Platform,
            "ENVIRONMENT" => ScopeKind::Environment,
            "TENANT" => ScopeKind::Tenant,
            "WORKFLOW_TYPE" => ScopeKind::WorkflowType,
            "WORKFLOW_VERSION" => ScopeKind::WorkflowVersion,
            "APPROVED_INSTANCE_OVERRIDE" => ScopeKind::ApprovedInstanceOverride,
            _ => anyhow::bail!("unknown configuration scope {}", self.kind),
        };
        ConfigurationScope::new(kind, self.reference).map_err(Into::into)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EnginePolicyDto {
    snapshot_interval_events: u32,
    max_events_per_decision: u32,
    #[serde(default = "default_max_loop_iterations")]
    max_loop_iterations: u32,
    #[serde(default = "default_max_expression_eval_steps")]
    max_expression_eval_steps: u32,
    #[serde(default)]
    history_level: Option<String>,
    max_multi_instance_cardinality: u32,
    default_multi_instance_parallelism: u32,
    command_timeout_ms: u64,
    optimistic_conflict_retry: RetryPolicyDto,
    local_wasm: LocalWasmPolicyDto,
    event_payload_key_scope: String,
    authorization_audit_key_scope: String,
    boundary_runtime: BoundaryWorkerConfig,
    workers: EngineWorkerPolicyDto,
}

const fn default_max_loop_iterations() -> u32 {
    DEFAULT_MAX_LOOP_ITERATIONS
}

const fn default_max_expression_eval_steps() -> u32 {
    DEFAULT_MAX_EXPRESSION_EVAL_STEPS
}

impl EnginePolicyDto {
    fn into_domain(self) -> Result<EnginePolicy> {
        Ok(EnginePolicy {
            snapshot_interval_events: self.snapshot_interval_events,
            max_events_per_decision: self.max_events_per_decision,
            max_loop_iterations: self.max_loop_iterations,
            max_expression_eval_steps: self.max_expression_eval_steps,
            history_level: match self.history_level.as_deref() {
                Some("NONE") => HistoryLevel::None,
                Some("INSTANCE") => HistoryLevel::Instance,
                Some("ACTIVITY") => HistoryLevel::Activity,
                Some("AUDIT") => HistoryLevel::Audit,
                None | Some("FULL") => DEFAULT_HISTORY_LEVEL,
                Some(other) => anyhow::bail!("unknown history_level {other}"),
            },
            max_multi_instance_cardinality: self.max_multi_instance_cardinality,
            default_multi_instance_parallelism: self.default_multi_instance_parallelism,
            boundary_runtime: boundary_policy(&self.boundary_runtime),
            command_timeout_ms: self.command_timeout_ms,
            optimistic_conflict_retry: self.optimistic_conflict_retry.into_domain(),
            local_wasm: self.local_wasm.into_domain(),
            event_payload_key_scope: KeyScope::new(self.event_payload_key_scope)?,
            authorization_audit_key_scope: KeyScope::new(self.authorization_audit_key_scope)?,
            workers: self.workers.into_domain(),
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EngineWorkerPolicyDto {
    poll_interval_ms: u64,
    outbox_batch_size: u32,
    outbox_retry: RetryPolicyDto,
    local_task_batch_size: u32,
    local_task_retry: RetryPolicyDto,
    remote: RemoteWorkerPolicyDto,
}

impl EngineWorkerPolicyDto {
    const fn into_domain(self) -> EngineWorkerPolicy {
        EngineWorkerPolicy {
            poll_interval_ms: self.poll_interval_ms,
            outbox_batch_size: self.outbox_batch_size,
            outbox_retry: self.outbox_retry.into_domain(),
            local_task_batch_size: self.local_task_batch_size,
            local_task_retry: self.local_task_retry.into_domain(),
            remote: self.remote.into_domain(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoteWorkerPolicyDto {
    dispatch_batch_size: u32,
    max_workers: u32,
    max_credit_per_worker: u32,
    max_capabilities_per_worker: u32,
    lease_duration_ms: u64,
    heartbeat_timeout_ms: u64,
    max_identifier_bytes: u32,
    max_protocol_version_bytes: u32,
    stream_channel_capacity: u32,
    max_input_bytes: u32,
    max_output_bytes: u32,
    max_attempts: u32,
    retry_delay_ms: u64,
}

impl RemoteWorkerPolicyDto {
    const fn into_domain(self) -> RemoteWorkerPolicy {
        RemoteWorkerPolicy {
            dispatch_batch_size: self.dispatch_batch_size,
            max_workers: self.max_workers,
            max_credit_per_worker: self.max_credit_per_worker,
            max_capabilities_per_worker: self.max_capabilities_per_worker,
            lease_duration_ms: self.lease_duration_ms,
            heartbeat_timeout_ms: self.heartbeat_timeout_ms,
            max_identifier_bytes: self.max_identifier_bytes,
            max_protocol_version_bytes: self.max_protocol_version_bytes,
            stream_channel_capacity: self.stream_channel_capacity,
            max_input_bytes: self.max_input_bytes,
            max_output_bytes: self.max_output_bytes,
            max_attempts: self.max_attempts,
            retry_delay_ms: self.retry_delay_ms,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RetryPolicyDto {
    max_attempts: u32,
    initial_backoff_ms: u64,
    max_backoff_ms: u64,
    multiplier_millis: u32,
}

impl RetryPolicyDto {
    const fn into_domain(self) -> RetryPolicy {
        RetryPolicy {
            max_attempts: self.max_attempts,
            initial_backoff_ms: self.initial_backoff_ms,
            max_backoff_ms: self.max_backoff_ms,
            multiplier_millis: self.multiplier_millis,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalWasmPolicyDto {
    max_module_bytes: u64,
    max_input_bytes: u64,
    max_output_bytes: u64,
    max_memory_bytes: u64,
    max_wasm_stack_bytes: u64,
    max_table_elements: u32,
    max_instances: u32,
    max_tables: u32,
    max_memories: u32,
    fuel: u64,
}

impl LocalWasmPolicyDto {
    const fn into_domain(self) -> LocalWasmPolicy {
        LocalWasmPolicy {
            max_module_bytes: self.max_module_bytes,
            max_input_bytes: self.max_input_bytes,
            max_output_bytes: self.max_output_bytes,
            max_memory_bytes: self.max_memory_bytes,
            max_wasm_stack_bytes: self.max_wasm_stack_bytes,
            max_table_elements: self.max_table_elements,
            max_instances: self.max_instances,
            max_tables: self.max_tables,
            max_memories: self.max_memories,
            fuel: self.fuel,
        }
    }
}
