mod batch_store;
mod boundary_store;
mod governance_store;
mod keys;
mod lifecycle;
mod raft_state;
mod remote_task_store;
mod workflow_store;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use bpmp_engine::{CommittedResult, StoreError};
use bpmp_payload_crypto::PayloadCryptoPort;
use bpmp_raft_state_machine::{AtomicStorageError, PreparedAtomicBatch};
use prost::Message;
use rocksdb::{
    BlockBasedOptions, Cache, ColumnFamilyDescriptor, DB, IteratorMode, Options, WriteOptions,
};
use serde::Serialize;
use thiserror::Error;

pub use lifecycle::ArchivedInstanceMeta;
pub use raft_state::{RawKeyValueRecord, RocksDbAtomicStateStorage};

use keys::{
    add_missing_precondition, cf, put_mutation, unavailable,
};

pub(super) const EVENTS_CF: &str = "events";
pub(super) const SNAPSHOTS_CF: &str = "snapshots";
pub(super) const STREAM_META_CF: &str = "stream_meta";
pub(super) const DEDUP_CF: &str = "dedup";
pub(super) const OUTBOX_CF: &str = "outbox";
pub(super) const IDEMPOTENCY_CF: &str = "idempotency";
pub(super) const AUTHORIZATION_AUDIT_CF: &str = "authorization_audit";
pub(super) const AUTHORIZATION_POLICY_BUNDLES_CF: &str = "authorization_policy_bundles";
pub(super) const OUTBOX_META_CF: &str = "outbox_meta";
pub(super) const BOUNDARY_SUBSCRIPTIONS_CF: &str = "boundary_subscriptions";
pub(super) const BOUNDARY_TIMER_INDEX_CF: &str = "boundary_timer_index";
pub(super) const BOUNDARY_TIMER_TENANT_INDEX_CF: &str = "boundary_timer_tenant_index";
pub(super) const BOUNDARY_SIGNALS_CF: &str = "boundary_signals";
pub(super) const BOUNDARY_SIGNAL_INDEX_CF: &str = "boundary_signal_index";
pub(super) const BOUNDARY_SIGNAL_SUB_INDEX_CF: &str = "boundary_signal_subscription_index";
pub(super) const BOUNDARY_META_CF: &str = "boundary_meta";
pub(super) const LOCAL_TASK_META_CF: &str = "local_task_meta";
pub(super) const REMOTE_TASKS_CF: &str = "remote_tasks";
pub(super) const REMOTE_TASK_READY_INDEX_CF: &str = "remote_task_ready_index";
pub(super) const REMOTE_TASK_LEASE_INDEX_CF: &str = "remote_task_lease_index";
pub(super) const COMPENSATION_LEDGER_CF: &str = "compensation_ledger";
pub(super) const DEAD_LETTER_REPLAYS_CF: &str = "dead_letter_replays";
pub(super) const BATCH_OPERATIONS_CF: &str = "batch_operations";
pub(super) const RECONCILIATION_WORK_ITEMS_CF: &str = "reconciliation_work_items";
pub(super) const GOVERNANCE_AUDIT_CF: &str = "governance_audit";
pub(super) const RUNTIME_DEPLOYMENT_EVENTS_CF: &str = "runtime_deployment_events";
pub(super) const COMPLETED_INSTANCE_INDEX_CF: &str = "completed_instance_index";
pub(super) const LIFECYCLE_TTL_INDEX_CF: &str = "lifecycle_ttl_index";
pub(super) const ARCHIVED_INSTANCE_META_CF: &str = "archived_instance_meta";
pub(super) const RAFT_APPLIED_COMMANDS_CF: &str = "raft_applied_commands";
pub(super) const RAFT_STATE_META_CF: &str = "raft_state_meta";
pub(crate) const RAFT_LOG_CF: &str = "raft_log";
pub(crate) const RAFT_META_CF: &str = "raft_meta";
pub(super) const STORAGE_SCHEMA_VERSION: u32 = 1;
pub(super) const OUTBOX_TAIL_KEY: &[u8] = b"tail";
pub(super) const OUTBOX_CHECKPOINT_KEY: &[u8] = b"publisher-checkpoint";
pub(super) const BOUNDARY_PROJECTION_CHECKPOINT_KEY: &[u8] = b"projection-checkpoint";
pub(super) const LOCAL_TASK_CHECKPOINT_KEY: &[u8] = b"checkpoint";
pub(super) const CALL_ACTIVITY_CHECKPOINT_KEY: &[u8] = b"call-activity-checkpoint";
pub(super) const SIGNAL_BROADCAST_CHECKPOINT_KEY: &[u8] = b"signal-broadcast-checkpoint";
pub(super) const RAFT_STATE_METADATA_KEY: &[u8] = b"metadata";

pub(super) const fn authoritative_column_families() -> &'static [&'static str] {
    &[
        EVENTS_CF,
        SNAPSHOTS_CF,
        STREAM_META_CF,
        DEDUP_CF,
        OUTBOX_CF,
        IDEMPOTENCY_CF,
        AUTHORIZATION_AUDIT_CF,
        OUTBOX_META_CF,
        BOUNDARY_SUBSCRIPTIONS_CF,
        BOUNDARY_TIMER_INDEX_CF,
        BOUNDARY_TIMER_TENANT_INDEX_CF,
        BOUNDARY_SIGNALS_CF,
        BOUNDARY_SIGNAL_INDEX_CF,
        BOUNDARY_SIGNAL_SUB_INDEX_CF,
        BOUNDARY_META_CF,
        LOCAL_TASK_META_CF,
        REMOTE_TASKS_CF,
        REMOTE_TASK_READY_INDEX_CF,
        REMOTE_TASK_LEASE_INDEX_CF,
        COMPENSATION_LEDGER_CF,
        DEAD_LETTER_REPLAYS_CF,
        BATCH_OPERATIONS_CF,
        RECONCILIATION_WORK_ITEMS_CF,
        GOVERNANCE_AUDIT_CF,
        RUNTIME_DEPLOYMENT_EVENTS_CF,
        COMPLETED_INSTANCE_INDEX_CF,
        LIFECYCLE_TTL_INDEX_CF,
        ARCHIVED_INSTANCE_META_CF,
        RAFT_APPLIED_COMMANDS_CF,
    ]
}

#[derive(Debug, Clone)]
pub struct RocksDbConfig {
    pub path: PathBuf,
    pub max_open_files: i32,
    pub write_buffer_size_bytes: usize,
    pub max_background_jobs: i32,
    pub max_replay_events: usize,
}

#[derive(Debug, Serialize)]
pub struct RocksDbDiagnostics {
    pub background_errors: Option<u64>,
    pub write_stopped: Option<u64>,
    pub pending_compaction_bytes: Option<u64>,
    pub memtable_bytes: Option<u64>,
}

impl RocksDbConfig {
    /// Validates operational `RocksDB` settings supplied by configuration.
    ///
    /// # Errors
    ///
    /// Returns [`RocksDbConfigError`] when a required path/value is empty or non-positive.
    pub fn validate(&self) -> Result<(), RocksDbConfigError> {
        if self.path.as_os_str().is_empty() {
            return Err(RocksDbConfigError::EmptyPath);
        }
        if self.max_open_files <= 0 {
            return Err(RocksDbConfigError::NonPositive("max_open_files"));
        }
        if self.write_buffer_size_bytes == 0 {
            return Err(RocksDbConfigError::NonPositive("write_buffer_size_bytes"));
        }
        if self.max_background_jobs <= 0 {
            return Err(RocksDbConfigError::NonPositive("max_background_jobs"));
        }
        if self.max_replay_events == 0 {
            return Err(RocksDbConfigError::NonPositive("max_replay_events"));
        }
        Ok(())
    }
}

pub struct RocksDbWorkflowStore<C> {
    pub(super) db: Arc<DB>,
    pub(super) crypto: C,
    pub(super) max_replay_events: usize,
    // P0 single-node commits serialize here so version/dedup checks and WriteBatch are atomic.
    pub(super) commit_lock: Arc<Mutex<()>>,
    pub(super) raft_log_lock: Arc<Mutex<()>>,
    pub(super) authorization_bundle_lock: Arc<Mutex<()>>,
}


#[derive(Debug)]
pub enum WorkflowCommitPreparation {
    AlreadyCommitted(CommittedResult),
    Proposal(PreparedAtomicBatch),
}


impl<C: PayloadCryptoPort> RocksDbWorkflowStore<C> {
    /// Persists the latest signature-verified authorization bundle for a tenant.
    /// The synchronous local write completes before the Kafka consumer ACKs the publication.
    ///
    /// # Errors
    /// Returns [`StoreError`] when the bundle is invalid, regresses a version, conflicts with an existing sequence, or storage fails.
    pub fn persist_verified_authorization_bundle(
        &self,
        bundle: &bpmp_authz_contracts::authorization::v1::AuthorizationPolicyBundle,
        raw: &[u8],
    ) -> Result<Vec<u8>, StoreError> {
        use bpmp_authz_contracts::authorization::v1::AuthorizationPolicyBundle;

        if bundle.tenant_id.is_empty() || bundle.bundle_sequence == 0 || raw.is_empty() {
            return Err(StoreError::CorruptData(
                "verified authorization bundle identity is invalid".into(),
            ));
        }
        if AuthorizationPolicyBundle::decode(raw)
            .map_err(|error| StoreError::CorruptData(error.to_string()))?
            != *bundle
            || bundle.encode_to_vec() != raw
        {
            return Err(StoreError::CorruptData(
                "authorization bundle bytes do not match verified bundle".into(),
            ));
        }
        let _guard = self
            .authorization_bundle_lock
            .lock()
            .map_err(|error| StoreError::Unavailable(error.to_string()))?;
        let family = cf(&self.db, AUTHORIZATION_POLICY_BUNDLES_CF)?;
        if let Some(current_raw) = self
            .db
            .get_cf(family, bundle.tenant_id.as_bytes())
            .map_err(unavailable)?
        {
            let current = AuthorizationPolicyBundle::decode(current_raw.as_ref())
                .map_err(|error| StoreError::CorruptData(error.to_string()))?;
            if current.tenant_id != bundle.tenant_id {
                return Err(StoreError::CorruptData(
                    "authorization bundle tenant key does not match value".into(),
                ));
            }
            if current.bundle_sequence > bundle.bundle_sequence {
                return Ok(current_raw.clone());
            }
            if current.bundle_sequence == bundle.bundle_sequence {
                return if current.content_hash == bundle.content_hash {
                    Ok(current_raw.clone())
                } else {
                    Err(StoreError::CorruptData(
                        "authorization bundle sequence was reused with different content".into(),
                    ))
                };
            }
            if current.catalog_version > bundle.catalog_version
                || current.revoke_epoch > bundle.revoke_epoch
            {
                return Err(StoreError::CorruptData(
                    "authorization bundle catalog or revoke epoch regressed".into(),
                ));
            }
        }
        let mut options = WriteOptions::default();
        options.set_sync(true);
        self.db
            .put_cf_opt(family, bundle.tenant_id.as_bytes(), raw, &options)
            .map_err(unavailable)?;
        Ok(raw.to_vec())
    }

    /// Visits persisted policy bundles before the Engine begins serving commands.
    ///
    /// # Errors
    /// Returns [`StoreError`] when storage is unavailable, persisted bytes are corrupt, the restore bound is exceeded, or the visitor fails.
    pub fn visit_authorization_policy_bundles(
        &self,
        mut visit: impl FnMut(&[u8]) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        let family = cf(&self.db, AUTHORIZATION_POLICY_BUNDLES_CF)?;
        let mut count = 0usize;
        for item in self.db.iterator_cf(family, IteratorMode::Start) {
            let (tenant_id, raw) = item.map_err(unavailable)?;
            count += 1;
            if count > 100_000 {
                return Err(StoreError::Unavailable(
                    "authorization policy bundle count exceeds the restore limit".into(),
                ));
            }
            let bundle =
                bpmp_authz_contracts::authorization::v1::AuthorizationPolicyBundle::decode(
                    raw.as_ref(),
                )
                .map_err(|error| StoreError::CorruptData(error.to_string()))?;
            if tenant_id.as_ref() != bundle.tenant_id.as_bytes() {
                return Err(StoreError::CorruptData(
                    "authorization bundle tenant key does not match value".into(),
                ));
            }
            visit(raw.as_ref())?;
        }
        Ok(())
    }

    /// Reads native storage health counters without scanning workflow events.
    ///
    /// # Errors
    /// Returns [`StoreError`] when `RocksDB` cannot read its diagnostic properties.
    pub fn diagnostics(&self) -> Result<BTreeMap<String, RocksDbDiagnostics>, StoreError> {
        let mut result = BTreeMap::new();
        for name in authoritative_column_families().iter().copied().chain([
            RAFT_LOG_CF,
            RAFT_META_CF,
            RAFT_STATE_META_CF,
        ]) {
            let family = cf(&self.db, name)?;
            let property = |key| {
                self.db
                    .property_int_value_cf(family, key)
                    .map_err(unavailable)
            };
            result.insert(
                name.to_owned(),
                RocksDbDiagnostics {
                    background_errors: property("rocksdb.background-errors")?,
                    write_stopped: property("rocksdb.is-write-stopped")?,
                    pending_compaction_bytes: property(
                        "rocksdb.estimate-pending-compaction-bytes",
                    )?,
                    memtable_bytes: property("rocksdb.cur-size-all-mem-tables")?,
                },
            );
        }
        Ok(result)
    }

    /// Creates a consistent native checkpoint in a new directory outside the live DB.
    ///
    /// # Errors
    /// Returns [`StoreError`] for unsafe paths, existing destinations or storage failures.
    pub fn create_checkpoint(&self, destination: &std::path::Path) -> Result<(), StoreError> {
        let source = std::fs::canonicalize(self.db.path())
            .map_err(|error| StoreError::Unavailable(error.to_string()))?;
        let parent = destination
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        let parent = std::fs::canonicalize(parent)
            .map_err(|error| StoreError::Unavailable(error.to_string()))?;
        let name = destination.file_name().ok_or_else(|| {
            StoreError::Unavailable("checkpoint destination requires a directory name".into())
        })?;
        let target = parent.join(name);
        if target.starts_with(source) || target.exists() {
            return Err(StoreError::Unavailable(
                "checkpoint destination must be new and outside the live database".into(),
            ));
        }
        rocksdb::checkpoint::Checkpoint::new(&self.db)
            .map_err(unavailable)?
            .create_checkpoint(target)
            .map_err(unavailable)
    }

    /// Opens the authoritative local `RocksDB` with all required column families
    /// and bounded shared LRU block cache + DB-wide write buffer cap.
    ///
    /// # Errors
    ///
    /// Returns [`RocksDbOpenError`] when configuration is invalid or `RocksDB` cannot open.
    #[allow(clippy::needless_pass_by_value)]
    pub fn open(config: RocksDbConfig, crypto: C) -> Result<Self, RocksDbOpenError> {
        let block_cache_bytes = config
            .write_buffer_size_bytes
            .saturating_mul(4)
            .clamp(16 * 1024 * 1024, 256 * 1024 * 1024);
        let db_write_buffer_bytes = config
            .write_buffer_size_bytes
            .saturating_mul(4)
            .max(16 * 1024 * 1024);
        Self::open_with_memory_budget(config, block_cache_bytes, db_write_buffer_bytes, crypto)
    }

    /// Opens the authoritative local `RocksDB` with explicit shared LRU block cache
    /// and total cross-CF memtable write-buffer budget.
    ///
    /// # Errors
    ///
    /// Returns [`RocksDbOpenError`] when configuration is invalid or `RocksDB` cannot open.
    #[allow(clippy::needless_pass_by_value)]
    pub fn open_with_memory_budget(
        config: RocksDbConfig,
        block_cache_capacity_bytes: usize,
        db_write_buffer_size_bytes: usize,
        crypto: C,
    ) -> Result<Self, RocksDbOpenError> {
        config.validate()?;
        let mut options = Options::default();
        options.create_if_missing(true);
        options.create_missing_column_families(true);
        options.set_max_open_files(config.max_open_files);
        options.set_write_buffer_size(config.write_buffer_size_bytes);
        options.set_db_write_buffer_size(db_write_buffer_size_bytes.max(config.write_buffer_size_bytes));
        options.set_max_background_jobs(config.max_background_jobs);
        let shared_cache = Cache::new_lru_cache(block_cache_capacity_bytes.max(1024 * 1024));
        let descriptors = [
            EVENTS_CF,
            SNAPSHOTS_CF,
            STREAM_META_CF,
            DEDUP_CF,
            OUTBOX_CF,
            IDEMPOTENCY_CF,
            AUTHORIZATION_AUDIT_CF,
            AUTHORIZATION_POLICY_BUNDLES_CF,
            OUTBOX_META_CF,
            BOUNDARY_SUBSCRIPTIONS_CF,
            BOUNDARY_TIMER_INDEX_CF,
            BOUNDARY_TIMER_TENANT_INDEX_CF,
            BOUNDARY_SIGNALS_CF,
            BOUNDARY_SIGNAL_INDEX_CF,
            BOUNDARY_SIGNAL_SUB_INDEX_CF,
            BOUNDARY_META_CF,
            LOCAL_TASK_META_CF,
            REMOTE_TASKS_CF,
            REMOTE_TASK_READY_INDEX_CF,
            REMOTE_TASK_LEASE_INDEX_CF,
            COMPENSATION_LEDGER_CF,
            DEAD_LETTER_REPLAYS_CF,
        BATCH_OPERATIONS_CF,
            RECONCILIATION_WORK_ITEMS_CF,
            GOVERNANCE_AUDIT_CF,
            RUNTIME_DEPLOYMENT_EVENTS_CF,
            COMPLETED_INSTANCE_INDEX_CF,
            LIFECYCLE_TTL_INDEX_CF,
            ARCHIVED_INSTANCE_META_CF,
            RAFT_APPLIED_COMMANDS_CF,
            RAFT_STATE_META_CF,
            RAFT_LOG_CF,
            RAFT_META_CF,
        ]
        .into_iter()
        .map(|name| {
            let mut family_options = Options::default();
            family_options.set_write_buffer_size(config.write_buffer_size_bytes);
            family_options.set_level_compaction_dynamic_level_bytes(true);
            let mut block_opts = BlockBasedOptions::default();
            block_opts.set_block_cache(&shared_cache);
            block_opts.set_cache_index_and_filter_blocks(true);
            block_opts.set_pin_l0_filter_and_index_blocks_in_cache(true);
            family_options.set_block_based_table_factory(&block_opts);
            ColumnFamilyDescriptor::new(name, family_options)
        });
        let db = DB::open_cf_descriptors(&options, &config.path, descriptors)
            .map_err(|error| RocksDbOpenError::Open(error.to_string()))?;
        Ok(Self {
            db: Arc::new(db),
            crypto,
            max_replay_events: config.max_replay_events,
            commit_lock: Arc::new(Mutex::new(())),
            raft_log_lock: Arc::new(Mutex::new(())),
            authorization_bundle_lock: Arc::new(Mutex::new(())),
        })
    }

    /// Creates the local durable apply half of the `OpenRaft` state machine.
    ///
    /// `max_snapshot_bytes` is resolved from versioned operational configuration;
    /// snapshots fail closed before unbounded memory growth.
    ///
    /// # Errors
    ///
    /// Returns [`AtomicStorageError`] for a zero snapshot bound.
    pub fn authoritative_state_storage(
        &self,
        max_snapshot_bytes: u64,
    ) -> Result<RocksDbAtomicStateStorage, AtomicStorageError> {
        if max_snapshot_bytes == 0 {
            return Err(AtomicStorageError(
                "max_snapshot_bytes must be positive".into(),
            ));
        }
        Ok(RocksDbAtomicStateStorage::new(
            Arc::clone(&self.db),
            Arc::clone(&self.commit_lock),
            Arc::from(
                authoritative_column_families()
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>(),
            ),
            max_snapshot_bytes,
        ))
    }

    /// Reads immutable deployment records replicated through Engine Raft.
    ///
    /// # Errors
    /// Returns [`StoreError`] when the bounded scan fails or its scope/bound is invalid.
    pub fn read_runtime_deployment_records(
        &self,
        prefix: &[u8],
        limit: usize,
    ) -> Result<Vec<RawKeyValueRecord>, StoreError> {
        self.authoritative_state_storage(u64::MAX)
            .and_then(|storage| storage.scan_prefix(RUNTIME_DEPLOYMENT_EVENTS_CF, prefix, limit))
            .map_err(|error| StoreError::Unavailable(error.to_string()))
    }

    /// Prepares an append-only deployment intent or acknowledgement for Raft.
    /// Returns `None` when an identical record has already been applied locally.
    ///
    /// # Errors
    /// Returns [`StoreError`] when identity is invalid, the key is already bound to different bytes, or storage fails.
    pub fn prepare_runtime_deployment_record(
        &self,
        command_id: &str,
        key: Vec<u8>,
        value: Vec<u8>,
    ) -> Result<Option<PreparedAtomicBatch>, StoreError> {
        if command_id.trim().is_empty() || key.is_empty() || value.is_empty() {
            return Err(StoreError::Unavailable(
                "runtime deployment record identity is invalid".into(),
            ));
        }
        let family = cf(&self.db, RUNTIME_DEPLOYMENT_EVENTS_CF)?;
        if let Some(existing) = self.db.get_cf(family, &key).map_err(unavailable)? {
            if existing.as_ref() == value {
                return Ok(None);
            }
            return Err(StoreError::CorruptData(
                "runtime deployment record key is already bound to different content".into(),
            ));
        }
        let mut scope = b"runtime-deployment/".to_vec();
        scope.extend_from_slice(command_id.as_bytes());
        let mut preconditions = Vec::with_capacity(1);
        add_missing_precondition(
            &mut preconditions,
            RUNTIME_DEPLOYMENT_EVENTS_CF,
            key.clone(),
        );
        Ok(Some(PreparedAtomicBatch::new(
            command_id.to_owned(),
            scope,
            preconditions,
            vec![put_mutation(RUNTIME_DEPLOYMENT_EVENTS_CF, key, value)],
            Vec::new(),
        )))
    }

    /// Creates the persistent `OpenRaft` log half backed by this node's `RocksDB`.
    #[must_use]
    pub fn raft_log_storage(&self) -> crate::RocksDbRaftLogStorage {
        crate::RocksDbRaftLogStorage::new(Arc::clone(&self.db), Arc::clone(&self.raft_log_lock))
    }

}

#[derive(Debug, Error)]
pub enum RocksDbConfigError {
    #[error("RocksDB path must not be empty")]
    EmptyPath,
    #[error("RocksDB setting {0} must be greater than zero")]
    NonPositive(&'static str),
}

#[derive(Debug, Error)]
pub enum RocksDbOpenError {
    #[error(transparent)]
    Configuration(#[from] RocksDbConfigError),
    #[error("failed to open RocksDB: {0}")]
    Open(String),
}

