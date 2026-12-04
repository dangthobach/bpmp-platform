#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::BTreeSet;
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use thiserror::Error;

use bpmp_adapter_kms::VaultTransitConfig;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeConfig {
    pub listen_addr: SocketAddr,
    pub data_path: PathBuf,
    pub tls: TlsConfig,
    pub wir: WirConfig,
    pub configuration_resolver: Option<ConfigurationResolverConfig>,
    pub branch_scope_resolver: Option<BranchScopeResolverConfig>,
    pub authorization: AuthorizationConfig,
    #[serde(default)]
    pub payload_keys: Vec<PayloadKeyConfig>,
    #[serde(default)]
    pub allow_development_file_keys: bool,
    pub payload_kms: Option<VaultTransitConfig>,
    pub rocksdb: RocksDbRuntimeConfig,
    pub raft: RaftRuntimeConfig,
    pub grpc: GrpcConfig,
    pub workers: WorkerConfig,
    pub kafka: KafkaConfig,
    pub wasm_modules: Vec<WasmModuleConfig>,
}

impl RuntimeConfig {
    pub fn load(path: &Path) -> Result<Self, RuntimeConfigError> {
        let bytes = fs::read(path).map_err(RuntimeConfigError::Read)?;
        let config: Self = serde_json::from_slice(&bytes).map_err(RuntimeConfigError::Decode)?;
        config.validate()?;
        Ok(config)
    }

    #[allow(clippy::too_many_lines)]
    fn validate(&self) -> Result<(), RuntimeConfigError> {
        if self.wir.artifacts.is_empty()
            || self.authorization.policy_bundles.is_empty()
            || self.authorization.actor_keys.is_empty()
            || self.authorization.workload_keys.is_empty()
            || self.authorization.policy_keys.is_empty()
            || self.kafka.brokers.is_empty()
            || self
                .authorization
                .internal_dispatch
                .actor_id
                .trim()
                .is_empty()
            || self
                .authorization
                .internal_dispatch
                .workload_id
                .trim()
                .is_empty()
            || self
                .authorization
                .internal_dispatch
                .actor_signing_key_id
                .trim()
                .is_empty()
            || self
                .authorization
                .internal_dispatch
                .workload_signing_key_id
                .trim()
                .is_empty()
            || self.authorization.internal_dispatch.proof_ttl_ms == 0
            || self.workers.boundary.worker_id.trim().is_empty()
            || self.tls.server_certificate.as_os_str().is_empty()
            || self.tls.server_private_key.as_os_str().is_empty()
            || self.tls.client_ca.as_os_str().is_empty()
        {
            return Err(RuntimeConfigError::Invalid(
                "artifact, key, policy, and Kafka collections must not be empty",
            ));
        }
        if self.payload_keys.is_empty() == self.payload_kms.is_none() {
            return Err(RuntimeConfigError::Invalid(
                "configure exactly one payload key source: dev file keys or production KMS",
            ));
        }
        if !self.payload_keys.is_empty() && !self.allow_development_file_keys {
            return Err(RuntimeConfigError::Invalid(
                "file payload keys are development-only and require an explicit opt-in",
            ));
        }
        if let Some(kms) = &self.payload_kms {
            kms.validate().map_err(|_| {
                RuntimeConfigError::Invalid("production payload KMS configuration is invalid")
            })?;
        }
        self.validate_configuration_source()?;
        if let Some(resolver) = &self.branch_scope_resolver {
            resolver.validate()?;
        }
        self.validate_remote_workers()?;
        self.kafka.validate()?;
        for value in [
            self.workers.boundary.projection_batch_size,
            self.workers.boundary.dispatch_batch_size,
            self.workers.boundary.max_dispatch_attempts,
            self.workers.boundary.max_expression_bytes,
            self.workers.boundary.max_signal_id_bytes,
            self.workers.boundary.max_reference_bytes,
            self.workers.boundary.max_subscriptions_per_instance,
        ] {
            if value == 0 {
                return Err(RuntimeConfigError::Invalid(
                    "boundary worker bounds must be positive",
                ));
            }
        }
        for value in [
            self.grpc.max_decoding_bytes,
            self.grpc.max_encoding_bytes,
            self.grpc.admission_rate_rps as usize,
            self.grpc.admission_burst as usize,
            self.workers.outbox_batch_size,
            self.workers.local_task_batch_size,
            self.workers.local_task_max_attempts as usize,
        ] {
            if value == 0 {
                return Err(RuntimeConfigError::Invalid(
                    "configured bounds must be positive",
                ));
            }
        }
        for value in [
            self.grpc.request_timeout_ms,
            self.workers.poll_interval_ms,
            self.workers.outbox_initial_retry_ms,
            self.workers.outbox_max_retry_ms,
            self.workers.local_task_initial_retry_ms,
            self.workers.local_task_max_retry_ms,
        ] {
            if value == 0 {
                return Err(RuntimeConfigError::Invalid(
                    "configured durations must be positive",
                ));
            }
        }
        if self.workers.outbox_max_retry_ms < self.workers.outbox_initial_retry_ms
            || self.workers.outbox_retry_multiplier_millis < 1_000
            || self.workers.local_task_max_retry_ms < self.workers.local_task_initial_retry_ms
            || self.workers.local_task_retry_multiplier_millis < 1_000
            || self.workers.outbox_max_attempts == 0
        {
            return Err(RuntimeConfigError::Invalid(
                "outbox retry policy is invalid",
            ));
        }
        self.raft.validate()?;
        validate_wasm_modules(&self.wasm_modules)?;
        Ok(())
    }

    fn validate_configuration_source(&self) -> Result<(), RuntimeConfigError> {
        if self.wir.configurations.is_empty() == self.configuration_resolver.is_none() {
            return Err(RuntimeConfigError::Invalid(
                "configure exactly one configuration source",
            ));
        }
        if let Some(resolver) = &self.configuration_resolver {
            resolver.validate()?;
        }
        Ok(())
    }

    fn validate_remote_workers(&self) -> Result<(), RuntimeConfigError> {
        let remote = &self.authorization.remote_workers;
        if self
            .authorization
            .governance_client_certificate_sha256
            .is_empty()
            || self
                .authorization
                .governance_client_certificate_sha256
                .iter()
                .any(|fingerprint| !valid_sha256_hex(fingerprint))
            || self
                .authorization
                .management_client_certificate_sha256
                .iter()
                .any(|fingerprint| !valid_sha256_hex(fingerprint))
            || self
                .authorization
                .deployment_client_certificate_sha256
                .is_empty()
            || self
                .authorization
                .deployment_client_certificate_sha256
                .iter()
                .any(|fingerprint| !valid_sha256_hex(fingerprint))
            || self
                .authorization
                .history_client_certificate_sha256
                .is_empty()
            || self
                .authorization
                .history_client_certificate_sha256
                .iter()
                .any(|fingerprint| !valid_sha256_hex(fingerprint))
            || remote.allowed_protocol_versions.is_empty()
            || remote
                .allowed_protocol_versions
                .iter()
                .any(|value| value.trim().is_empty())
            || remote.assignment_signing_key.as_os_str().is_empty()
            || remote.assignment_signing_key_id.trim().is_empty()
            || remote.max_registration_proof_ttl_ms == 0
            || remote.identities.is_empty()
        {
            return Err(RuntimeConfigError::Invalid(
                "remote worker trust configuration is incomplete",
            ));
        }
        let mut protocols = BTreeSet::new();
        let mut fingerprints = BTreeSet::new();
        for protocol in &remote.allowed_protocol_versions {
            if !protocols.insert(protocol.as_str()) {
                return Err(RuntimeConfigError::Invalid(
                    "remote worker protocol versions must be unique",
                ));
            }
        }
        for identity in &remote.identities {
            if identity.workload_id.trim().is_empty()
                || identity.tenant_ids.is_empty()
                || identity
                    .tenant_ids
                    .iter()
                    .any(|tenant| tenant.trim().is_empty())
                || !valid_sha256_hex(&identity.certificate_sha256_hex)
                || !fingerprints.insert(identity.certificate_sha256_hex.as_str())
            {
                return Err(RuntimeConfigError::Invalid(
                    "remote worker identities must have unique certificate fingerprints and tenants",
                ));
            }
        }
        Ok(())
    }
}

fn validate_wasm_modules(modules: &[WasmModuleConfig]) -> Result<(), RuntimeConfigError> {
    if modules.iter().any(|module| {
        module.implementation_ref.trim().is_empty()
            || module.implementation_version.trim().is_empty()
            || module.path.as_os_str().is_empty()
            || !is_sha256_version(&module.implementation_version)
            || module
                .service_task_types
                .iter()
                .any(|task_type| task_type.trim().is_empty())
    }) {
        return Err(RuntimeConfigError::Invalid(
            "WASM module registry entry is invalid",
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TlsConfig {
    pub server_certificate: PathBuf,
    pub server_private_key: PathBuf,
    pub client_ca: PathBuf,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WirConfig {
    pub verification_key: PathBuf,
    pub artifacts: Vec<PathBuf>,
    pub configurations: Vec<PathBuf>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigurationResolverConfig {
    pub endpoint: String,
    pub tls_domain: String,
    pub platform_reference: String,
    pub environment_reference: String,
    pub timeout_ms: u64,
    pub max_attempts: u32,
    pub retry_delay_ms: u64,
    pub max_decoding_bytes: usize,
    pub max_encoding_bytes: usize,
}

impl ConfigurationResolverConfig {
    fn validate(&self) -> Result<(), RuntimeConfigError> {
        if self.endpoint.trim().is_empty()
            || self.tls_domain.trim().is_empty()
            || self.platform_reference.trim().is_empty()
            || self.environment_reference.trim().is_empty()
            || self.timeout_ms == 0
            || self.max_attempts == 0
            || self.retry_delay_ms == 0
            || self.max_decoding_bytes == 0
            || self.max_encoding_bytes == 0
        {
            return Err(RuntimeConfigError::Invalid(
                "configuration resolver settings are invalid",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BranchScopeResolverConfig {
    pub endpoint: String,
    pub timeout_ms: u64,
    #[serde(default = "default_branch_scope_resolver_concurrency")]
    pub max_concurrent_requests: usize,
}

const fn default_branch_scope_resolver_concurrency() -> usize {
    4
}

impl BranchScopeResolverConfig {
    fn validate(&self) -> Result<(), RuntimeConfigError> {
        if !self.endpoint.starts_with("https://")
            || self.timeout_ms == 0
            || !(1..=64).contains(&self.max_concurrent_requests)
        {
            return Err(RuntimeConfigError::Invalid(
                "branch scope resolver requires HTTPS, a positive timeout, and 1..=64 workers",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthorizationConfig {
    pub actor_keys: Vec<VerificationKeyConfig>,
    pub workload_keys: Vec<VerificationKeyConfig>,
    pub policy_keys: Vec<VerificationKeyConfig>,
    pub policy_bundles: Vec<PathBuf>,
    pub jwks: PathBuf,
    pub jwt_issuers: Vec<String>,
    pub jwt_audiences: Vec<String>,
    pub jwt_algorithms: Vec<String>,
    pub max_proof_bytes: usize,
    pub max_roles: usize,
    pub max_capabilities: usize,
    pub max_policy_bytes: usize,
    pub max_policy_grants: usize,
    pub max_jwks_keys: usize,
    pub clock_skew_seconds: u64,
    pub internal_dispatch: InternalDispatchConfig,
    pub remote_workers: RemoteWorkerAuthorizationConfig,
    pub governance_client_certificate_sha256: Vec<String>,
    #[serde(default)]
    pub management_client_certificate_sha256: Vec<String>,
    #[serde(default)]
    pub deployment_client_certificate_sha256: Vec<String>,
    #[serde(default)]
    pub history_client_certificate_sha256: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InternalDispatchConfig {
    pub actor_signing_key: PathBuf,
    pub actor_signing_key_id: String,
    pub workload_signing_key: PathBuf,
    pub workload_signing_key_id: String,
    pub actor_id: String,
    pub workload_id: String,
    pub roles: Vec<String>,
    pub capabilities: Vec<String>,
    pub proof_ttl_ms: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteWorkerAuthorizationConfig {
    pub allowed_protocol_versions: Vec<String>,
    pub identities: Vec<RemoteWorkerIdentityConfig>,
    pub assignment_signing_key: PathBuf,
    pub assignment_signing_key_id: String,
    pub max_registration_proof_ttl_ms: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteWorkerIdentityConfig {
    pub workload_id: String,
    pub certificate_sha256_hex: String,
    pub tenant_ids: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerificationKeyConfig {
    pub key_id: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PayloadKeyConfig {
    pub key_scope: String,
    pub key_version: String,
    pub key_epoch: u64,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RocksDbRuntimeConfig {
    pub max_open_files: i32,
    pub write_buffer_size_bytes: usize,
    pub max_background_jobs: i32,
    pub max_replay_events: usize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RaftRuntimeConfig {
    pub max_inflight_proposals: usize,
    pub max_prepare_attempts: u32,
    pub proposal_timeout_ms: u64,
    pub snapshot_directory: PathBuf,
    pub max_snapshot_transfer_bytes: u64,
    pub snapshot_chunk_bytes: u64,
    pub peer_max_message_bytes: usize,
    pub cluster_name: String,
    pub node_id: u64,
    pub peer_listen_addr: SocketAddr,
    pub peers: Vec<RaftPeerConfig>,
    pub bootstrap: bool,
    pub heartbeat_interval_ms: u64,
    pub election_timeout_min_ms: u64,
    pub election_timeout_max_ms: u64,
    pub rpc_timeout_ms: u64,
    pub authorized_methods: Vec<String>,
    pub max_conditions: u32,
    pub max_mutations: u32,
    pub max_batch_bytes: u64,
    pub max_snapshot_bytes: u64,
    #[serde(default = "default_max_payload_entries")]
    pub max_payload_entries: u64,
    pub append_only_column_families: BTreeSet<String>,
}

const fn default_max_payload_entries() -> u64 {
    64
}

impl RaftRuntimeConfig {
    fn validate(&self) -> Result<(), RuntimeConfigError> {
        if self.max_inflight_proposals == 0
            || self.max_inflight_proposals > 4096
            || !(1..=20).contains(&self.max_prepare_attempts)
            || !(1..=1024).contains(&self.max_payload_entries)
            || self.proposal_timeout_ms == 0
            || self.cluster_name.trim().is_empty()
            || self.node_id == 0
            || self.heartbeat_interval_ms == 0
            || self.election_timeout_min_ms <= self.heartbeat_interval_ms
            || self.election_timeout_max_ms <= self.election_timeout_min_ms
            || self.rpc_timeout_ms == 0
            || self.max_conditions == 0
            || self.max_mutations == 0
            || self.max_batch_bytes == 0
            || self.max_snapshot_bytes == 0
            || self.max_snapshot_transfer_bytes == 0
            || self.snapshot_directory.as_os_str().is_empty()
            || self.snapshot_chunk_bytes == 0
            || !raft_payload_fits(self.snapshot_chunk_bytes, self.peer_max_message_bytes)
            || !raft_payload_fits(self.max_batch_bytes, self.peer_max_message_bytes)
            || self.authorized_methods.is_empty()
            || self.peers.is_empty()
        {
            return Err(RuntimeConfigError::Invalid(
                "Raft identities, timeouts, bounds, and peers must be valid",
            ));
        }
        let node_ids = validate_peer_directory(&self.peers)?;
        let methods = self.authorized_methods.iter().collect::<BTreeSet<_>>();
        if methods.len() != self.authorized_methods.len()
            || self
                .authorized_methods
                .iter()
                .any(|method| !method.starts_with('/'))
        {
            return Err(RuntimeConfigError::Invalid(
                "Raft authorized methods must be unique fully-qualified paths",
            ));
        }
        if !node_ids.contains(&self.node_id) {
            return Err(RuntimeConfigError::Invalid(
                "Raft peer directory must include the local node",
            ));
        }
        let required_append_only = [
            "events",
            "dedup",
            "outbox",
            "idempotency",
            "authorization_audit",
            "compensation_ledger",
            "governance_audit",
            "runtime_deployment_events",
            "raft_applied_commands",
        ];
        if required_append_only
            .iter()
            .any(|name| !self.append_only_column_families.contains(*name))
        {
            return Err(RuntimeConfigError::Invalid(
                "Raft append-only column families omit required authoritative records",
            ));
        }
        Ok(())
    }
}

fn validate_peer_directory(peers: &[RaftPeerConfig]) -> Result<BTreeSet<u64>, RuntimeConfigError> {
    let mut node_ids = BTreeSet::new();
    let mut addresses = BTreeSet::new();
    for peer in peers {
        if peer.node_id == 0
            || peer.raft_address.trim().is_empty()
            || peer.tls_domain.trim().is_empty()
            || !valid_sha256_hex(&peer.certificate_sha256_hex)
            || !node_ids.insert(peer.node_id)
            || !addresses.insert(peer.raft_address.as_str())
        {
            return Err(RuntimeConfigError::Invalid(
                "Raft peer identities and addresses must be valid and unique",
            ));
        }
    }
    Ok(node_ids)
}

fn raft_payload_fits(bytes: u64, message_limit: usize) -> bool {
    // JSON byte arrays need up to four bytes per source byte, plus the envelope.
    bytes
        .checked_mul(4)
        .and_then(|size| size.checked_add(65_536))
        .is_some_and(|size| size <= message_limit as u64)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RaftPeerConfig {
    pub node_id: u64,
    pub raft_address: String,
    pub tls_domain: String,
    pub certificate_sha256_hex: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrpcConfig {
    pub max_decoding_bytes: usize,
    pub max_encoding_bytes: usize,
    pub request_timeout_ms: u64,
    pub admission_rate_rps: u32,
    pub admission_burst: u32,
    pub reflection_enabled: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerConfig {
    pub poll_interval_ms: u64,
    pub outbox_batch_size: usize,
    pub outbox_max_attempts: u32,
    pub outbox_initial_retry_ms: u64,
    pub outbox_max_retry_ms: u64,
    pub outbox_retry_multiplier_millis: u32,
    pub boundary: BoundaryWorkerConfig,
    pub local_task_batch_size: usize,
    pub local_task_max_attempts: u32,
    pub local_task_initial_retry_ms: u64,
    pub local_task_max_retry_ms: u64,
    pub local_task_retry_multiplier_millis: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WasmModuleConfig {
    pub implementation_ref: String,
    pub implementation_version: String,
    pub path: PathBuf,
    #[serde(default)]
    pub service_task_types: Vec<String>,
}

fn is_sha256_version(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|digest| {
        digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

fn valid_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoundaryWorkerConfig {
    pub projection_batch_size: u32,
    pub dispatch_batch_size: u32,
    pub max_dispatch_attempts: u32,
    pub retry_delay_ms: u64,
    pub lease_duration_ms: u64,
    pub max_timer_horizon_ms: u64,
    pub max_expression_bytes: u32,
    pub worker_id: String,
    pub max_signal_id_bytes: u32,
    pub max_reference_bytes: u32,
    pub max_subscriptions_per_instance: u32,
    #[serde(default = "default_max_signal_broadcast_targets")]
    pub max_signal_broadcast_targets: u32,
}

const fn default_max_signal_broadcast_targets() -> u32 {
    bpmp_domain_core::DEFAULT_MAX_SIGNAL_BROADCAST_TARGETS
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KafkaConfig {
    pub brokers: Vec<String>,
    pub client_id: String,
    pub security: KafkaSecurityConfig,
    pub topics: KafkaTopicConfig,
    pub consumer_groups: KafkaConsumerGroupConfig,
    pub message_timeout_ms: u64,
    pub max_message_bytes: usize,
    pub max_inflight: u32,
    pub consumer_poll_timeout_ms: u64,
    pub consumer_session_timeout_ms: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KafkaSecurityConfig {
    pub protocol: String,
    pub ca_location: Option<PathBuf>,
    pub certificate_location: Option<PathBuf>,
    pub key_location: Option<PathBuf>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KafkaTopicConfig {
    pub committed_events: String,
    pub configuration_publications: String,
    pub authorization_policy_bundles: String,
    pub authorization_policy_bundle_acknowledgements: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KafkaConsumerGroupConfig {
    pub configuration_reloader: String,
    pub authorization_policy_bundles: String,
}

impl KafkaConfig {
    fn validate(&self) -> Result<(), RuntimeConfigError> {
        if self.brokers.is_empty()
            || self.brokers.iter().any(|broker| {
                broker.trim().is_empty()
                    || broker.contains("://")
                    || broker.rsplit_once(':').is_none()
            })
            || !valid_client_id(&self.client_id)
            || !valid_kafka_name(&self.topics.committed_events)
            || !valid_kafka_name(&self.topics.configuration_publications)
            || !valid_kafka_name(&self.topics.authorization_policy_bundles)
            || !valid_kafka_name(&self.topics.authorization_policy_bundle_acknowledgements)
            || !valid_kafka_name(&self.consumer_groups.configuration_reloader)
            || !valid_kafka_name(&self.consumer_groups.authorization_policy_bundles)
            || self.message_timeout_ms == 0
            || self.max_message_bytes == 0
            || self.max_inflight == 0
            || self.consumer_poll_timeout_ms == 0
            || self.consumer_session_timeout_ms <= self.consumer_poll_timeout_ms
        {
            return Err(RuntimeConfigError::Invalid("Kafka settings are invalid"));
        }
        match self.security.protocol.as_str() {
            "PLAINTEXT"
                if self.security.ca_location.is_none()
                    && self.security.certificate_location.is_none()
                    && self.security.key_location.is_none() => {}
            "SSL"
                if self.security.ca_location.is_some()
                    && self.security.certificate_location.is_some()
                    && self.security.key_location.is_some() => {}
            _ => {
                return Err(RuntimeConfigError::Invalid(
                    "Kafka security settings are invalid",
                ));
            }
        }
        Ok(())
    }
}

fn valid_client_id(value: &str) -> bool {
    value.starts_with("bpmp-")
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn valid_kafka_name(value: &str) -> bool {
    let parts = value.split('.').collect::<Vec<_>>();
    parts.len() == 5
        && parts[0] == "bpmp"
        && parts[3].strip_prefix('v').is_some_and(|version| {
            !version.is_empty()
                && !version.starts_with('0')
                && version.bytes().all(|byte| byte.is_ascii_digit())
        })
        && parts
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != 3)
            .all(|(_, part)| {
                !part.is_empty()
                    && part.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                    })
            })
}

#[derive(Debug, Error)]
pub enum RuntimeConfigError {
    #[error("read runtime configuration: {0}")]
    Read(std::io::Error),
    #[error("decode runtime configuration: {0}")]
    Decode(serde_json::Error),
    #[error("invalid runtime configuration: {0}")]
    Invalid(&'static str),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_configuration_fails_closed() {
        let decoded = serde_json::from_slice::<RuntimeConfig>(br"{}");
        assert!(decoded.is_err());
    }

    #[test]
    fn peer_wire_budget_covers_json_expansion_and_rejects_overflow() {
        assert!(raft_payload_fits(131_072, 1_048_576));
        assert!(!raft_payload_fits(3 * 1024 * 1024, 1_048_576));
        assert!(raft_payload_fits(4_194_304, 33_554_432));
        assert!(!raft_payload_fits(u64::MAX, usize::MAX));
    }

    #[test]
    fn raft_peers_may_share_a_pinned_certificate() {
        let peers = (1..=3)
            .map(|node_id| RaftPeerConfig {
                node_id,
                raft_address: format!("engine{node_id}:7101"),
                tls_domain: format!("engine{node_id}"),
                certificate_sha256_hex: "ab".repeat(32),
            })
            .collect::<Vec<_>>();

        assert_eq!(validate_peer_directory(&peers).unwrap().len(), 3);
    }

    #[test]
    fn wasm_versions_must_be_full_sha256_pins() {
        assert!(is_sha256_version(&format!("sha256:{}", "a".repeat(64))));
        assert!(!is_sha256_version("latest"));
        assert!(!is_sha256_version("sha256:abc"));
    }

    #[test]
    fn remote_worker_certificate_fingerprint_is_exact_sha256() {
        assert!(valid_sha256_hex(&"ab".repeat(32)));
        assert!(!valid_sha256_hex("sha256:abc"));
        assert!(!valid_sha256_hex(&"z1".repeat(32)));
    }

    #[test]
    fn branch_scope_resolver_concurrency_is_bounded() {
        assert!(
            BranchScopeResolverConfig {
                endpoint: "https://authz.example".into(),
                timeout_ms: 500,
                max_concurrent_requests: 1,
            }
            .validate()
            .is_ok()
        );
        assert!(
            BranchScopeResolverConfig {
                endpoint: "https://authz.example".into(),
                timeout_ms: 500,
                max_concurrent_requests: 65,
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn kafka_names_are_versioned_and_environment_scoped() {
        assert!(valid_kafka_name(
            "bpmp.configuration.publications.v1.production"
        ));
        assert!(valid_kafka_name(
            "bpmp.engine.configuration-reloader.v1.e2e"
        ));
        assert!(!valid_kafka_name("bpmp.engine.events.e2e"));
        assert!(!valid_kafka_name(
            "bpmp.configuration.publications.v1.PRODUCTION"
        ));
    }
}
