//! `OpenRaft` state machine for exact, bounded authoritative write batches.
//!
//! Leaders prepare ciphertext and immutable metadata once. Raft replicates the
//! resulting bytes, and every node evaluates the same preconditions before one
//! atomic local apply. External I/O is deliberately excluded from `apply()`.

pub mod multi_raft;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufReader, BufWriter, Write as _};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use openraft::storage::{RaftStateMachine, Snapshot};
use openraft::{
    BasicNode, EntryPayload, LogId, OptionalSend, RaftSnapshotBuilder, SnapshotMeta, StorageError,
    StorageIOError, StoredMembership,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use thiserror::Error;

mod snapshot;
pub use snapshot::SnapshotFile;

pub type NodeId = u64;
pub type ValueDigest = [u8; 32];

openraft::declare_raft_types!(
    pub TypeConfig:
        D = PreparedAtomicBatch,
        R = ApplyResponse,
        Node = BasicNode,
        SnapshotData = SnapshotFile,
);

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct StateMachineLimits {
    pub max_conditions: u32,
    pub max_mutations: u32,
    pub max_batch_bytes: u64,
    pub max_snapshot_bytes: u64,
    pub snapshot_directory: PathBuf,
    pub append_only_column_families: BTreeSet<String>,
}

impl StateMachineLimits {
    /// Validates dynamic state-machine safety limits.
    ///
    /// # Errors
    ///
    /// Returns [`BatchValidationError`] when any bound is zero or a configured
    /// column-family name is empty.
    pub fn validate(&self) -> Result<(), BatchValidationError> {
        if self.max_conditions == 0
            || self.max_mutations == 0
            || self.max_batch_bytes == 0
            || self.max_snapshot_bytes == 0
            || self.snapshot_directory.as_os_str().is_empty()
        {
            return Err(BatchValidationError::InvalidLimits);
        }
        if self
            .append_only_column_families
            .iter()
            .any(|name| name.trim().is_empty())
        {
            return Err(BatchValidationError::InvalidLimits);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct StorageKey {
    pub column_family: String,
    pub key: Vec<u8>,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub enum ExpectedValue {
    Missing,
    Digest(ValueDigest),
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct Precondition {
    pub storage_key: StorageKey,
    pub expected: ExpectedValue,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub enum Mutation {
    Put {
        storage_key: StorageKey,
        value: Vec<u8>,
    },
    Delete {
        storage_key: StorageKey,
    },
}

impl Mutation {
    fn storage_key(&self) -> &StorageKey {
        match self {
            Self::Put { storage_key, .. } | Self::Delete { storage_key } => storage_key,
        }
    }
}

pub const OUTBOX_COLUMN_FAMILY: &str = "outbox";
pub const OUTBOX_META_COLUMN_FAMILY: &str = "outbox_meta";
pub const OUTBOX_TAIL_KEY: &[u8] = b"tail";

/// Deferred outbox entry whose contiguous global sequence is assigned
/// deterministically inside the sequential Raft `apply()` loop.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct OutboxAppend {
    pub tenant_id: String,
    pub instance_id: String,
    pub sequence: u64,
    pub event_id: String,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct PreparedAtomicBatch {
    pub command_id: String,
    pub idempotency_scope: Vec<u8>,
    pub preconditions: Vec<Precondition>,
    pub mutations: Vec<Mutation>,
    #[serde(default)]
    pub outbox_appends: Vec<OutboxAppend>,
    pub response_payload: Vec<u8>,
    pub batch_digest: ValueDigest,
}

impl PreparedAtomicBatch {
    #[must_use]
    pub fn new(
        command_id: String,
        idempotency_scope: Vec<u8>,
        preconditions: Vec<Precondition>,
        mutations: Vec<Mutation>,
        response_payload: Vec<u8>,
    ) -> Self {
        Self::new_with_outbox(
            command_id,
            idempotency_scope,
            preconditions,
            mutations,
            Vec::new(),
            response_payload,
        )
    }

    #[must_use]
    pub fn new_with_outbox(
        command_id: String,
        idempotency_scope: Vec<u8>,
        preconditions: Vec<Precondition>,
        mutations: Vec<Mutation>,
        outbox_appends: Vec<OutboxAppend>,
        response_payload: Vec<u8>,
    ) -> Self {
        let mut batch = Self {
            command_id,
            idempotency_scope,
            preconditions,
            mutations,
            outbox_appends,
            response_payload,
            batch_digest: [0; 32],
        };
        batch.batch_digest = batch.calculate_digest();
        batch
    }

    /// Validates integrity, bounds, duplicate keys and append-only semantics.
    ///
    /// # Errors
    ///
    /// Returns [`BatchValidationError`] without applying any mutation.
    pub fn validate(&self, limits: &StateMachineLimits) -> Result<(), BatchValidationError> {
        limits.validate()?;
        if self.command_id.trim().is_empty() || self.idempotency_scope.is_empty() {
            return Err(BatchValidationError::MissingIdentity);
        }
        if self.calculate_digest() != self.batch_digest {
            return Err(BatchValidationError::DigestMismatch);
        }
        if self.preconditions.len() > limits.max_conditions as usize {
            return Err(BatchValidationError::ConditionLimitExceeded);
        }
        if self
            .mutations
            .len()
            .saturating_add(self.outbox_appends.len())
            > limits.max_mutations as usize
        {
            return Err(BatchValidationError::MutationLimitExceeded);
        }
        let serialized_size = serde_json::to_vec(self)
            .map_err(|_| BatchValidationError::Serialization)?
            .len() as u64;
        if serialized_size > limits.max_batch_bytes {
            return Err(BatchValidationError::BatchByteLimitExceeded);
        }

        let mut conditions = BTreeSet::new();
        for condition in &self.preconditions {
            validate_storage_key(&condition.storage_key)?;
            if !conditions.insert(condition.storage_key.clone()) {
                return Err(BatchValidationError::DuplicateCondition);
            }
        }
        let mut mutations = BTreeSet::new();
        for mutation in &self.mutations {
            let key = mutation.storage_key();
            validate_storage_key(key)?;
            if !mutations.insert(key.clone()) {
                return Err(BatchValidationError::DuplicateMutation);
            }
            if !self.outbox_appends.is_empty()
                && key.column_family == OUTBOX_META_COLUMN_FAMILY
                && key.key == OUTBOX_TAIL_KEY
            {
                return Err(BatchValidationError::DuplicateMutation);
            }
            if limits
                .append_only_column_families
                .contains(&key.column_family)
                && (matches!(mutation, Mutation::Delete { .. })
                    || !self.preconditions.iter().any(|condition| {
                        condition.storage_key == *key
                            && condition.expected == ExpectedValue::Missing
                    }))
            {
                return Err(BatchValidationError::AppendOnlyViolation);
            }
        }
        for append in &self.outbox_appends {
            if append.tenant_id.trim().is_empty()
                || append.instance_id.trim().is_empty()
                || append.event_id.trim().is_empty()
            {
                return Err(BatchValidationError::InvalidOutboxAppend);
            }
        }
        Ok(())
    }

    fn calculate_digest(&self) -> ValueDigest {
        let mut hasher = Sha256::new();
        let domain: &[u8] = if self.outbox_appends.is_empty() {
            b"bpmp-authoritative-atomic-batch-v1"
        } else {
            b"bpmp-authoritative-atomic-batch-v2"
        };
        digest_bytes(&mut hasher, domain);
        digest_bytes(&mut hasher, self.command_id.as_bytes());
        digest_bytes(&mut hasher, &self.idempotency_scope);
        hasher.update((self.preconditions.len() as u64).to_be_bytes());
        for condition in &self.preconditions {
            digest_key(&mut hasher, &condition.storage_key);
            match condition.expected {
                ExpectedValue::Missing => hasher.update([0]),
                ExpectedValue::Digest(digest) => {
                    hasher.update([1]);
                    hasher.update(digest);
                }
            }
        }
        hasher.update((self.mutations.len() as u64).to_be_bytes());
        for mutation in &self.mutations {
            match mutation {
                Mutation::Put { storage_key, value } => {
                    hasher.update([1]);
                    digest_key(&mut hasher, storage_key);
                    digest_bytes(&mut hasher, value);
                }
                Mutation::Delete { storage_key } => {
                    hasher.update([2]);
                    digest_key(&mut hasher, storage_key);
                }
            }
        }
        digest_bytes(&mut hasher, &self.response_payload);
        if !self.outbox_appends.is_empty() {
            hasher.update((self.outbox_appends.len() as u64).to_be_bytes());
            for append in &self.outbox_appends {
                digest_bytes(&mut hasher, append.tenant_id.as_bytes());
                digest_bytes(&mut hasher, append.instance_id.as_bytes());
                hasher.update(append.sequence.to_be_bytes());
                digest_bytes(&mut hasher, append.event_id.as_bytes());
            }
        }
        hasher.finalize().into()
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub enum ApplyOutcome {
    Applied,
    Duplicate,
    PreconditionFailed { condition_index: u32 },
    Rejected { reason: String },
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ApplyResponse {
    pub command_id: String,
    pub batch_digest: ValueDigest,
    pub outcome: ApplyOutcome,
    pub response_payload: Vec<u8>,
}

#[derive(Debug, Error, Clone, Eq, PartialEq)]
pub enum BatchValidationError {
    #[error("state-machine limits are invalid")]
    InvalidLimits,
    #[error("batch command or idempotency identity is missing")]
    MissingIdentity,
    #[error("batch digest does not match its canonical contents")]
    DigestMismatch,
    #[error("batch condition count exceeds configured limit")]
    ConditionLimitExceeded,
    #[error("batch mutation count exceeds configured limit")]
    MutationLimitExceeded,
    #[error("serialized batch exceeds configured byte limit")]
    BatchByteLimitExceeded,
    #[error("batch cannot be serialized")]
    Serialization,
    #[error("storage key has an empty column family or key")]
    InvalidStorageKey,
    #[error("batch contains duplicate preconditions")]
    DuplicateCondition,
    #[error("batch contains duplicate mutations")]
    DuplicateMutation,
    #[error("batch would overwrite or delete append-only state")]
    AppendOnlyViolation,
    #[error("batch contains an invalid deferred outbox append")]
    InvalidOutboxAppend,
}

#[derive(Debug, Error, Clone, Eq, PartialEq)]
#[error("authoritative state storage failed: {0}")]
pub struct AtomicStorageError(pub String);

#[derive(Debug, Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct StateMachineMetadata {
    pub last_applied: Option<LogId<NodeId>>,
    pub membership: StoredMembership<NodeId, BasicNode>,
}

#[derive(Debug, Error, Clone, Eq, PartialEq)]
pub enum StateMachineInitializationError {
    #[error(transparent)]
    InvalidLimits(#[from] BatchValidationError),
    #[error(transparent)]
    Storage(#[from] AtomicStorageError),
}

pub trait AtomicStateStorage: Clone + Send + Sync + 'static {
    /// Loads the last durably applied Raft position and membership.
    ///
    /// # Errors
    ///
    /// Returns [`AtomicStorageError`] when metadata cannot be read or decoded.
    fn load_metadata(&self) -> Result<StateMachineMetadata, AtomicStorageError>;

    /// Persists metadata for a blank or membership entry.
    ///
    /// # Errors
    ///
    /// Returns [`AtomicStorageError`] when local durable storage is unavailable.
    fn persist_metadata(&self, metadata: &StateMachineMetadata) -> Result<(), AtomicStorageError>;

    /// Applies a complete batch under one local atomic durability boundary.
    ///
    /// # Errors
    ///
    /// Returns [`AtomicStorageError`] when local durable storage is unavailable.
    fn apply(
        &self,
        batch: &PreparedAtomicBatch,
        limits: &StateMachineLimits,
        metadata: &StateMachineMetadata,
    ) -> Result<ApplyResponse, AtomicStorageError>;

    /// Exports one bounded, internally consistent application snapshot.
    ///
    /// # Errors
    ///
    /// Returns [`AtomicStorageError`] when state cannot be read or encoded.
    fn export_snapshot(&self) -> Result<Vec<u8>, AtomicStorageError> {
        self.export_snapshot_with_metadata().map(|(bytes, _)| bytes)
    }

    /// Captures application bytes and Raft metadata at the same atomic read point.
    ///
    /// # Errors
    /// Returns [`AtomicStorageError`] if the consistent snapshot cannot be exported.
    fn export_snapshot_with_metadata(
        &self,
    ) -> Result<(Vec<u8>, StateMachineMetadata), AtomicStorageError>;

    /// Replaces application state atomically from a verified Raft snapshot.
    ///
    /// # Errors
    ///
    /// Returns [`AtomicStorageError`] when the snapshot is invalid or cannot be installed.
    fn install_snapshot(
        &self,
        snapshot: &[u8],
        metadata: &StateMachineMetadata,
    ) -> Result<(), AtomicStorageError>;
}

#[derive(Debug, Clone, Default)]
pub struct InMemoryAtomicStateStorage {
    inner: Arc<Mutex<InMemoryState>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct InMemoryState {
    records: BTreeMap<StorageKey, Vec<u8>>,
    applied: BTreeMap<Vec<u8>, AppliedCommand>,
    metadata: StateMachineMetadata,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct SerializableInMemoryState {
    records: Vec<(StorageKey, Vec<u8>)>,
    applied: Vec<(Vec<u8>, AppliedCommand)>,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
struct AppliedCommand {
    command_id: String,
    batch_digest: ValueDigest,
    response_payload: Vec<u8>,
}

impl InMemoryAtomicStateStorage {
    /// Reads one record from test state storage.
    ///
    /// # Errors
    ///
    /// Returns [`AtomicStorageError`] if the internal lock was poisoned.
    pub fn get(&self, key: &StorageKey) -> Result<Option<Vec<u8>>, AtomicStorageError> {
        self.inner
            .lock()
            .map_err(lock_error)
            .map(|state| state.records.get(key).cloned())
    }
}

impl AtomicStateStorage for InMemoryAtomicStateStorage {
    fn load_metadata(&self) -> Result<StateMachineMetadata, AtomicStorageError> {
        self.inner
            .lock()
            .map_err(lock_error)
            .map(|state| state.metadata.clone())
    }

    fn persist_metadata(&self, metadata: &StateMachineMetadata) -> Result<(), AtomicStorageError> {
        self.inner.lock().map_err(lock_error)?.metadata = metadata.clone();
        Ok(())
    }

    fn apply(
        &self,
        batch: &PreparedAtomicBatch,
        limits: &StateMachineLimits,
        metadata: &StateMachineMetadata,
    ) -> Result<ApplyResponse, AtomicStorageError> {
        let mut state = self.inner.lock().map_err(lock_error)?;
        if let Err(error) = batch.validate(limits) {
            state.metadata = metadata.clone();
            return Ok(rejected(batch, error.to_string()));
        }
        if let Some(applied) = state.applied.get(&batch.idempotency_scope) {
            let response = if applied.command_id == batch.command_id
                && applied.batch_digest == batch.batch_digest
            {
                ApplyResponse {
                    command_id: applied.command_id.clone(),
                    batch_digest: applied.batch_digest,
                    outcome: ApplyOutcome::Duplicate,
                    response_payload: applied.response_payload.clone(),
                }
            } else {
                rejected(batch, "idempotency-scope-conflict".into())
            };
            state.metadata = metadata.clone();
            return Ok(response);
        }
        for (index, condition) in batch.preconditions.iter().enumerate() {
            let actual = state.records.get(&condition.storage_key);
            let satisfied = match (&condition.expected, actual) {
                (ExpectedValue::Missing, None) => true,
                (ExpectedValue::Digest(expected), Some(value)) => value_digest(value) == *expected,
                _ => false,
            };
            if !satisfied {
                state.metadata = metadata.clone();
                return Ok(ApplyResponse {
                    command_id: batch.command_id.clone(),
                    batch_digest: batch.batch_digest,
                    outcome: ApplyOutcome::PreconditionFailed {
                        condition_index: u32::try_from(index).unwrap_or(u32::MAX),
                    },
                    response_payload: Vec::new(),
                });
            }
        }

        // The lock is the local atomic boundary for this test storage. The RocksDB
        // implementation maps this section to one sync WriteBatch.
        let mut next_records = state.records.clone();
        for mutation in &batch.mutations {
            match mutation {
                Mutation::Put { storage_key, value } => {
                    next_records.insert(storage_key.clone(), value.clone());
                }
                Mutation::Delete { storage_key } => {
                    next_records.remove(storage_key);
                }
            }
        }
        if !batch.outbox_appends.is_empty() {
            let tail_key = StorageKey {
                column_family: OUTBOX_META_COLUMN_FAMILY.into(),
                key: OUTBOX_TAIL_KEY.to_vec(),
            };
            let mut tail = match next_records.get(&tail_key) {
                None => 0_u64,
                Some(bytes) => {
                    let array: [u8; 8] = bytes.as_slice().try_into().map_err(|_| {
                        AtomicStorageError("corrupted outbox tail sequence".into())
                    })?;
                    u64::from_be_bytes(array)
                }
            };
            for append in &batch.outbox_appends {
                tail = tail
                    .checked_add(1)
                    .ok_or_else(|| AtomicStorageError("outbox sequence overflow".into()))?;
                let encoded = serde_json::to_vec(append)
                    .map_err(|error| AtomicStorageError(error.to_string()))?;
                next_records.insert(
                    StorageKey {
                        column_family: OUTBOX_COLUMN_FAMILY.into(),
                        key: tail.to_be_bytes().to_vec(),
                    },
                    encoded,
                );
            }
            next_records.insert(tail_key, tail.to_be_bytes().to_vec());
        }
        state.records = next_records;
        state.applied.insert(
            batch.idempotency_scope.clone(),
            AppliedCommand {
                command_id: batch.command_id.clone(),
                batch_digest: batch.batch_digest,
                response_payload: batch.response_payload.clone(),
            },
        );
        state.metadata = metadata.clone();
        Ok(ApplyResponse {
            command_id: batch.command_id.clone(),
            batch_digest: batch.batch_digest,
            outcome: ApplyOutcome::Applied,
            response_payload: batch.response_payload.clone(),
        })
    }

    fn export_snapshot_with_metadata(
        &self,
    ) -> Result<(Vec<u8>, StateMachineMetadata), AtomicStorageError> {
        let state = self.inner.lock().map_err(lock_error)?;
        let serializable = SerializableInMemoryState {
            records: state
                .records
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
            applied: state
                .applied
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        };
        let bytes = serde_json::to_vec(&serializable)
            .map_err(|error| AtomicStorageError(error.to_string()))?;
        Ok((bytes, state.metadata.clone()))
    }

    fn install_snapshot(
        &self,
        snapshot: &[u8],
        metadata: &StateMachineMetadata,
    ) -> Result<(), AtomicStorageError> {
        let serializable: SerializableInMemoryState = serde_json::from_slice(snapshot)
            .map_err(|error| AtomicStorageError(error.to_string()))?;
        let replacement = InMemoryState {
            records: serializable.records.into_iter().collect(),
            applied: serializable.applied.into_iter().collect(),
            metadata: metadata.clone(),
        };
        let mut state = self.inner.lock().map_err(lock_error)?;
        *state = replacement;
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedSnapshot {
    metadata: StateMachineMetadata,
    application_state: Vec<u8>,
}

#[derive(Debug, Clone)]
struct CurrentSnapshot {
    meta: SnapshotMeta<NodeId, BasicNode>,
    file: Arc<tempfile::NamedTempFile>,
}

#[derive(Debug, Clone)]
pub struct AuthoritativeStateMachine<S> {
    storage: S,
    limits: StateMachineLimits,
    last_applied: Option<LogId<NodeId>>,
    membership: StoredMembership<NodeId, BasicNode>,
    snapshot_index: u64,
    current_snapshot: Arc<Mutex<Option<CurrentSnapshot>>>,
}

impl<S: AtomicStateStorage> AuthoritativeStateMachine<S> {
    /// Creates the state-machine half of an `OpenRaft` node.
    ///
    /// # Errors
    ///
    /// Returns [`StateMachineInitializationError`] for unsafe dynamic bounds or
    /// unreadable durable metadata.
    pub fn new(
        storage: S,
        limits: StateMachineLimits,
    ) -> Result<Self, StateMachineInitializationError> {
        limits.validate()?;
        let metadata = storage.load_metadata()?;
        Ok(Self {
            storage,
            limits,
            last_applied: metadata.last_applied,
            membership: metadata.membership,
            snapshot_index: 0,
            current_snapshot: Arc::new(Mutex::new(None)),
        })
    }

    pub const fn storage(&self) -> &S {
        &self.storage
    }
}

impl<S: AtomicStateStorage> RaftSnapshotBuilder<TypeConfig> for AuthoritativeStateMachine<S> {
    async fn build_snapshot(&mut self) -> Result<Snapshot<TypeConfig>, StorageError<NodeId>> {
        let storage = self.storage.clone();
        let directory = self.limits.snapshot_directory.clone();
        let limit = self.limits.max_snapshot_bytes;
        let (file, metadata) =
            tokio::task::spawn_blocking(move || -> Result<_, AtomicStorageError> {
                let (application_state, metadata) = storage.export_snapshot_with_metadata()?;
                let file = tempfile::NamedTempFile::new_in(directory)
                    .map_err(|error| AtomicStorageError(error.to_string()))?;
                let mut writer = snapshot::BoundedWriter {
                    inner: BufWriter::new(file.as_file()),
                    remaining: limit,
                };
                serde_json::to_writer(
                    &mut writer,
                    &PersistedSnapshot {
                        metadata: metadata.clone(),
                        application_state,
                    },
                )
                .map_err(|error| AtomicStorageError(error.to_string()))?;
                writer
                    .flush()
                    .map_err(|error| AtomicStorageError(error.to_string()))?;
                drop(writer);
                Ok((Arc::new(file), metadata))
            })
            .await
            .map_err(|error| StorageIOError::read_state_machine(&error))?
            .map_err(|error| StorageIOError::read_state_machine(&error))?;
        let snapshot_id = match metadata.last_applied {
            Some(log_id) => format!(
                "{}-{}-{}",
                log_id.leader_id, log_id.index, self.snapshot_index
            ),
            None => format!("empty-{}", self.snapshot_index),
        };
        let meta = SnapshotMeta {
            last_log_id: metadata.last_applied,
            last_membership: metadata.membership,
            snapshot_id,
        };
        *self.current_snapshot.lock().map_err(|error| {
            StorageIOError::read_state_machine(&AtomicStorageError(error.to_string()))
        })? = Some(CurrentSnapshot {
            meta: meta.clone(),
            file: file.clone(),
        });
        Ok(Snapshot {
            meta,
            snapshot: Box::new(
                SnapshotFile::open(file, limit)
                    .map_err(|error| StorageIOError::read_state_machine(&error))?,
            ),
        })
    }
}

impl<S: AtomicStateStorage> RaftStateMachine<TypeConfig> for AuthoritativeStateMachine<S> {
    type SnapshotBuilder = Self;

    async fn applied_state(
        &mut self,
    ) -> Result<(Option<LogId<NodeId>>, StoredMembership<NodeId, BasicNode>), StorageError<NodeId>>
    {
        Ok((self.last_applied, self.membership.clone()))
    }

    async fn apply<I>(&mut self, entries: I) -> Result<Vec<ApplyResponse>, StorageError<NodeId>>
    where
        I: IntoIterator<Item = openraft::Entry<TypeConfig>> + OptionalSend,
        I::IntoIter: OptionalSend,
    {
        let entries = entries.into_iter();
        let mut responses = Vec::with_capacity(entries.size_hint().0);
        for entry in entries {
            let mut metadata = StateMachineMetadata {
                last_applied: Some(entry.log_id),
                membership: self.membership.clone(),
            };
            let response = match entry.payload {
                EntryPayload::Blank => {
                    self.storage
                        .persist_metadata(&metadata)
                        .map_err(|error| StorageIOError::write_state_machine(&error))?;
                    ApplyResponse {
                        command_id: String::new(),
                        batch_digest: [0; 32],
                        outcome: ApplyOutcome::Applied,
                        response_payload: Vec::new(),
                    }
                }
                EntryPayload::Normal(batch) => self
                    .storage
                    .apply(&batch, &self.limits, &metadata)
                    .map_err(|error| StorageIOError::write_state_machine(&error))?,
                EntryPayload::Membership(membership) => {
                    metadata.membership = StoredMembership::new(Some(entry.log_id), membership);
                    self.storage
                        .persist_metadata(&metadata)
                        .map_err(|error| StorageIOError::write_state_machine(&error))?;
                    ApplyResponse {
                        command_id: String::new(),
                        batch_digest: [0; 32],
                        outcome: ApplyOutcome::Applied,
                        response_payload: Vec::new(),
                    }
                }
            };
            self.last_applied = metadata.last_applied;
            self.membership = metadata.membership;
            responses.push(response);
        }
        Ok(responses)
    }

    async fn get_snapshot_builder(&mut self) -> Self::SnapshotBuilder {
        self.snapshot_index = self.snapshot_index.saturating_add(1);
        self.clone()
    }

    async fn begin_receiving_snapshot(
        &mut self,
    ) -> Result<Box<SnapshotFile>, StorageError<NodeId>> {
        let directory = self.limits.snapshot_directory.clone();
        let limit = self.limits.max_snapshot_bytes;
        let snapshot = tokio::task::spawn_blocking(move || SnapshotFile::create(&directory, limit))
            .await
            .map_err(|error| StorageIOError::write_state_machine(&error))?
            .map_err(|error| StorageIOError::write_state_machine(&error))?;
        Ok(Box::new(snapshot))
    }

    async fn install_snapshot(
        &mut self,
        meta: &SnapshotMeta<NodeId, BasicNode>,
        mut snapshot: Box<SnapshotFile>,
    ) -> Result<(), StorageError<NodeId>> {
        tokio::io::AsyncWriteExt::flush(&mut snapshot)
            .await
            .map_err(|error| StorageIOError::write_snapshot(Some(meta.signature()), &error))?;
        let file = snapshot.backing();
        let input = file.clone();
        let expected = meta.clone();
        let storage = self.storage.clone();
        let metadata = tokio::task::spawn_blocking(move || -> Result<_, AtomicStorageError> {
            let reader = input
                .reopen()
                .map_err(|error| AtomicStorageError(error.to_string()))?;
            let persisted: PersistedSnapshot = serde_json::from_reader(BufReader::new(reader))
                .map_err(|error| AtomicStorageError(error.to_string()))?;
            if persisted.metadata.last_applied != expected.last_log_id
                || persisted.metadata.membership != expected.last_membership
            {
                return Err(AtomicStorageError("snapshot metadata mismatch".into()));
            }
            storage.install_snapshot(&persisted.application_state, &persisted.metadata)?;
            Ok(persisted.metadata)
        })
        .await
        .map_err(|error| StorageIOError::write_snapshot(Some(meta.signature()), &error))?
        .map_err(|error| StorageIOError::write_snapshot(Some(meta.signature()), &error))?;
        self.last_applied = metadata.last_applied;
        self.membership = metadata.membership;
        *self.current_snapshot.lock().map_err(|error| {
            StorageIOError::write_state_machine(&AtomicStorageError(error.to_string()))
        })? = Some(CurrentSnapshot {
            meta: meta.clone(),
            file,
        });
        Ok(())
    }

    async fn get_current_snapshot(
        &mut self,
    ) -> Result<Option<Snapshot<TypeConfig>>, StorageError<NodeId>> {
        let current = self
            .current_snapshot
            .lock()
            .map_err(|error| {
                StorageIOError::read_state_machine(&AtomicStorageError(error.to_string()))
            })?
            .clone();
        current
            .as_ref()
            .map(|snapshot| {
                Ok(Snapshot {
                    meta: snapshot.meta.clone(),
                    snapshot: Box::new(
                        SnapshotFile::open(snapshot.file.clone(), self.limits.max_snapshot_bytes)
                            .map_err(|error| {
                            StorageIOError::read_snapshot(Some(snapshot.meta.signature()), &error)
                        })?,
                    ),
                })
            })
            .transpose()
    }
}

#[must_use]
pub fn value_digest(value: &[u8]) -> ValueDigest {
    Sha256::digest(value).into()
}

fn validate_storage_key(key: &StorageKey) -> Result<(), BatchValidationError> {
    if key.column_family.trim().is_empty() || key.key.is_empty() {
        return Err(BatchValidationError::InvalidStorageKey);
    }
    Ok(())
}

fn digest_key(hasher: &mut Sha256, key: &StorageKey) {
    digest_bytes(hasher, key.column_family.as_bytes());
    digest_bytes(hasher, &key.key);
}

fn digest_bytes(hasher: &mut Sha256, value: &[u8]) {
    hasher.update((value.len() as u64).to_be_bytes());
    hasher.update(value);
}

fn rejected(batch: &PreparedAtomicBatch, reason: String) -> ApplyResponse {
    ApplyResponse {
        command_id: batch.command_id.clone(),
        batch_digest: batch.batch_digest,
        outcome: ApplyOutcome::Rejected { reason },
        response_payload: Vec::new(),
    }
}

#[allow(clippy::needless_pass_by_value)]
fn lock_error<T>(error: std::sync::PoisonError<T>) -> AtomicStorageError {
    AtomicStorageError(error.to_string())
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn metadata() -> StateMachineMetadata {
        StateMachineMetadata::default()
    }

    fn limits() -> StateMachineLimits {
        StateMachineLimits {
            max_conditions: 16,
            max_snapshot_bytes: 1024 * 1024,
            snapshot_directory: std::env::temp_dir(),
            max_mutations: 16,
            max_batch_bytes: 64 * 1024,
            append_only_column_families: BTreeSet::from(["events".into(), "audit".into()]),
        }
    }

    fn key(cf: &str, key: &[u8]) -> StorageKey {
        StorageKey {
            column_family: cf.into(),
            key: key.to_vec(),
        }
    }

    #[test]
    fn batch_applies_all_mutations_and_duplicate_returns_original_result() {
        let storage = InMemoryAtomicStateStorage::default();
        let batch = PreparedAtomicBatch::new(
            "command-1".into(),
            b"tenant/actor/idempotency".to_vec(),
            vec![Precondition {
                storage_key: key("events", b"event-1"),
                expected: ExpectedValue::Missing,
            }],
            vec![
                Mutation::Put {
                    storage_key: key("events", b"event-1"),
                    value: b"ciphertext".to_vec(),
                },
                Mutation::Put {
                    storage_key: key("stream_meta", b"stream-1"),
                    value: 1_u64.to_be_bytes().to_vec(),
                },
            ],
            b"version-1".to_vec(),
        );

        let first = storage.apply(&batch, &limits(), &metadata()).unwrap();
        let duplicate = storage.apply(&batch, &limits(), &metadata()).unwrap();

        assert_eq!(first.outcome, ApplyOutcome::Applied);
        assert_eq!(duplicate.outcome, ApplyOutcome::Duplicate);
        assert_eq!(first.response_payload, duplicate.response_payload);
        assert_eq!(
            storage.get(&key("events", b"event-1")).unwrap(),
            Some(b"ciphertext".to_vec())
        );
    }

    #[test]
    fn deferred_outbox_appends_assign_contiguous_sequences_without_tail_contention() {
        let storage = InMemoryAtomicStateStorage::default();
        let batch_a = PreparedAtomicBatch::new_with_outbox(
            "cmd-a".into(),
            b"scope-a".to_vec(),
            vec![Precondition {
                storage_key: key("events", b"inst-a/1"),
                expected: ExpectedValue::Missing,
            }],
            vec![Mutation::Put {
                storage_key: key("events", b"inst-a/1"),
                value: b"cipher-a".to_vec(),
            }],
            vec![
                OutboxAppend {
                    tenant_id: "t1".into(),
                    instance_id: "inst-a".into(),
                    sequence: 1,
                    event_id: "evt-a-1".into(),
                },
                OutboxAppend {
                    tenant_id: "t1".into(),
                    instance_id: "inst-a".into(),
                    sequence: 2,
                    event_id: "evt-a-2".into(),
                },
            ],
            b"ok-a".to_vec(),
        );
        let batch_b = PreparedAtomicBatch::new_with_outbox(
            "cmd-b".into(),
            b"scope-b".to_vec(),
            vec![Precondition {
                storage_key: key("events", b"inst-b/1"),
                expected: ExpectedValue::Missing,
            }],
            vec![Mutation::Put {
                storage_key: key("events", b"inst-b/1"),
                value: b"cipher-b".to_vec(),
            }],
            vec![OutboxAppend {
                tenant_id: "t2".into(),
                instance_id: "inst-b".into(),
                sequence: 1,
                event_id: "evt-b-1".into(),
            }],
            b"ok-b".to_vec(),
        );

        let resp_a = storage.apply(&batch_a, &limits(), &metadata()).unwrap();
        let resp_b = storage.apply(&batch_b, &limits(), &metadata()).unwrap();
        assert_eq!(resp_a.outcome, ApplyOutcome::Applied);
        assert_eq!(resp_b.outcome, ApplyOutcome::Applied);

        assert_eq!(
            storage.get(&key(OUTBOX_META_COLUMN_FAMILY, OUTBOX_TAIL_KEY)).unwrap(),
            Some(3_u64.to_be_bytes().to_vec())
        );
        for seq in 1_u64..=3 {
            assert!(
                storage
                    .get(&key(OUTBOX_COLUMN_FAMILY, &seq.to_be_bytes()))
                    .unwrap()
                    .is_some()
            );
        }

        // Tampering with outbox_appends invalidates the v2 digest.
        let mut tampered = batch_b;
        tampered.outbox_appends[0].event_id = "evil".into();
        assert_eq!(
            tampered.validate(&limits()),
            Err(BatchValidationError::DigestMismatch)
        );
    }

    #[test]
    fn stale_precondition_changes_nothing() {
        let storage = InMemoryAtomicStateStorage::default();
        let seed = PreparedAtomicBatch::new(
            "seed".into(),
            b"seed-scope".to_vec(),
            Vec::new(),
            vec![Mutation::Put {
                storage_key: key("stream_meta", b"stream"),
                value: 2_u64.to_be_bytes().to_vec(),
            }],
            Vec::new(),
        );
        storage.apply(&seed, &limits(), &metadata()).unwrap();
        let stale = PreparedAtomicBatch::new(
            "stale".into(),
            b"stale-scope".to_vec(),
            vec![Precondition {
                storage_key: key("stream_meta", b"stream"),
                expected: ExpectedValue::Digest(value_digest(&1_u64.to_be_bytes())),
            }],
            vec![Mutation::Put {
                storage_key: key("reconciliation", b"item"),
                value: b"must-not-exist".to_vec(),
            }],
            Vec::new(),
        );

        let response = storage.apply(&stale, &limits(), &metadata()).unwrap();

        assert_eq!(
            response.outcome,
            ApplyOutcome::PreconditionFailed { condition_index: 0 }
        );
        assert_eq!(storage.get(&key("reconciliation", b"item")).unwrap(), None);
    }

    #[test]
    fn append_only_put_requires_missing_precondition() {
        let batch = PreparedAtomicBatch::new(
            "command".into(),
            b"scope".to_vec(),
            Vec::new(),
            vec![Mutation::Put {
                storage_key: key("events", b"event"),
                value: b"value".to_vec(),
            }],
            Vec::new(),
        );

        assert_eq!(
            batch.validate(&limits()),
            Err(BatchValidationError::AppendOnlyViolation)
        );
    }

    #[test]
    fn snapshot_round_trip_preserves_records_and_idempotency() {
        let storage = InMemoryAtomicStateStorage::default();
        let batch = PreparedAtomicBatch::new(
            "command".into(),
            b"scope".to_vec(),
            Vec::new(),
            vec![Mutation::Put {
                storage_key: key("stream_meta", b"stream"),
                value: b"state".to_vec(),
            }],
            b"response".to_vec(),
        );
        storage.apply(&batch, &limits(), &metadata()).unwrap();
        let snapshot = storage.export_snapshot().unwrap();
        let restored = InMemoryAtomicStateStorage::default();

        restored.install_snapshot(&snapshot, &metadata()).unwrap();

        assert_eq!(
            restored.get(&key("stream_meta", b"stream")).unwrap(),
            Some(b"state".to_vec())
        );
        assert_eq!(
            restored
                .apply(&batch, &limits(), &metadata())
                .unwrap()
                .outcome,
            ApplyOutcome::Duplicate
        );
    }

    #[tokio::test]
    async fn delayed_snapshot_builder_uses_metadata_from_its_actual_read_point() {
        let storage = InMemoryAtomicStateStorage::default();
        let mut machine = AuthoritativeStateMachine::new(storage.clone(), limits()).unwrap();
        let mut builder = RaftStateMachine::get_snapshot_builder(&mut machine).await;
        let log_id = LogId::new(openraft::CommittedLeaderId::new(4, 1), 12);
        let batch = PreparedAtomicBatch::new(
            "later".into(),
            b"later".to_vec(),
            Vec::new(),
            vec![Mutation::Put {
                storage_key: key("stream_meta", b"later"),
                value: b"new-state".to_vec(),
            }],
            Vec::new(),
        );
        RaftStateMachine::apply(
            &mut machine,
            [openraft::Entry::<TypeConfig> {
                log_id,
                payload: EntryPayload::Normal(batch),
            }],
        )
        .await
        .unwrap();
        let snapshot = RaftSnapshotBuilder::build_snapshot(&mut builder)
            .await
            .unwrap();
        assert_eq!(snapshot.meta.last_log_id, Some(log_id));
        let current = RaftStateMachine::get_current_snapshot(&mut machine)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(current.meta, snapshot.meta);
        let restored = InMemoryAtomicStateStorage::default();
        let mut follower = AuthoritativeStateMachine::new(restored.clone(), limits()).unwrap();
        RaftStateMachine::install_snapshot(&mut follower, &snapshot.meta, snapshot.snapshot)
            .await
            .unwrap();
        assert_eq!(
            restored.get(&key("stream_meta", b"later")).unwrap(),
            Some(b"new-state".to_vec())
        );
        assert_eq!(restored.load_metadata().unwrap().last_applied, Some(log_id));
    }

    #[tokio::test]
    async fn corrupt_or_mismatched_snapshot_never_changes_authoritative_state() {
        use tokio::io::AsyncWriteExt as _;
        let storage = InMemoryAtomicStateStorage::default();
        let mut machine = AuthoritativeStateMachine::new(storage.clone(), limits()).unwrap();
        let meta = SnapshotMeta {
            last_log_id: None,
            last_membership: StoredMembership::default(),
            snapshot_id: "invalid".into(),
        };
        for payload in [
            b"not-json".to_vec(),
            serde_json::to_vec(&PersistedSnapshot {
                metadata: StateMachineMetadata {
                    last_applied: Some(LogId::new(openraft::CommittedLeaderId::new(1, 1), 1)),
                    membership: StoredMembership::default(),
                },
                application_state: Vec::new(),
            })
            .unwrap(),
        ] {
            let before = storage.export_snapshot().unwrap();
            let mut received = RaftStateMachine::begin_receiving_snapshot(&mut machine)
                .await
                .unwrap();
            received.write_all(&payload).await.unwrap();
            assert!(
                RaftStateMachine::install_snapshot(&mut machine, &meta, received)
                    .await
                    .is_err()
            );
            assert_eq!(storage.export_snapshot().unwrap(), before);
            assert_eq!(
                storage.load_metadata().unwrap(),
                StateMachineMetadata::default()
            );
        }
    }

    #[tokio::test]
    async fn snapshot_builder_enforces_outer_wire_budget_and_cleans_failed_file() {
        let directory = tempfile::tempdir().unwrap();
        let mut bounds = limits();
        bounds.max_snapshot_bytes = 1;
        bounds.snapshot_directory = directory.path().to_owned();
        let mut machine =
            AuthoritativeStateMachine::new(InMemoryAtomicStateStorage::default(), bounds).unwrap();
        let mut builder = RaftStateMachine::get_snapshot_builder(&mut machine).await;
        assert!(
            RaftSnapshotBuilder::build_snapshot(&mut builder)
                .await
                .is_err()
        );
        assert!(
            RaftStateMachine::get_current_snapshot(&mut machine)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn openraft_apply_and_snapshot_install_preserve_authoritative_state() {
        let storage = InMemoryAtomicStateStorage::default();
        let mut state_machine = AuthoritativeStateMachine::new(storage.clone(), limits()).unwrap();
        let batch = PreparedAtomicBatch::new(
            "raft-command".into(),
            b"raft-scope".to_vec(),
            Vec::new(),
            vec![Mutation::Put {
                storage_key: key("stream_meta", b"stream"),
                value: 7_u64.to_be_bytes().to_vec(),
            }],
            b"committed-7".to_vec(),
        );
        let log_id = LogId::new(openraft::CommittedLeaderId::new(3, 1), 9);
        let entry = openraft::Entry::<TypeConfig> {
            log_id,
            payload: EntryPayload::Normal(batch.clone()),
        };

        let responses = RaftStateMachine::apply(&mut state_machine, [entry])
            .await
            .unwrap();
        let mut reopened = AuthoritativeStateMachine::new(storage.clone(), limits()).unwrap();
        assert_eq!(
            RaftStateMachine::applied_state(&mut reopened)
                .await
                .unwrap()
                .0,
            Some(log_id)
        );
        let mut builder = RaftStateMachine::get_snapshot_builder(&mut state_machine).await;
        let snapshot = RaftSnapshotBuilder::build_snapshot(&mut builder)
            .await
            .unwrap();
        let restored_storage = InMemoryAtomicStateStorage::default();
        let mut restored =
            AuthoritativeStateMachine::new(restored_storage.clone(), limits()).unwrap();
        RaftStateMachine::install_snapshot(&mut restored, &snapshot.meta, snapshot.snapshot)
            .await
            .unwrap();

        assert_eq!(responses[0].outcome, ApplyOutcome::Applied);
        assert_eq!(
            restored_storage
                .get(&key("stream_meta", b"stream"))
                .unwrap(),
            Some(7_u64.to_be_bytes().to_vec())
        );
        assert_eq!(
            restored_storage
                .apply(&batch, &limits(), &metadata())
                .unwrap()
                .outcome,
            ApplyOutcome::Duplicate
        );
        assert_eq!(
            RaftStateMachine::applied_state(&mut restored)
                .await
                .unwrap()
                .0,
            Some(log_id)
        );
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(100))]

        // Feature: rust-bpm-platform, Property 12: append-only records preserve order and immutability
        #[test]
        fn append_only_records_preserve_sequence_and_value(
            values in proptest::collection::vec(
                proptest::collection::vec(any::<u8>(), 0..64),
                1..12,
            ),
        ) {
            let storage = InMemoryAtomicStateStorage::default();
            let keys = (0..values.len())
                .map(|index| key("events", &(u64::try_from(index).unwrap() + 1).to_be_bytes()))
                .collect::<Vec<_>>();
            let batch = PreparedAtomicBatch::new(
                "append-sequence".into(),
                b"tenant/append-sequence".to_vec(),
                keys.iter().cloned().map(|storage_key| Precondition {
                    storage_key,
                    expected: ExpectedValue::Missing,
                }).collect(),
                keys.iter().cloned().zip(values.iter().cloned()).map(
                    |(storage_key, value)| Mutation::Put { storage_key, value },
                ).collect(),
                Vec::new(),
            );
            prop_assert_eq!(
                storage.apply(&batch, &limits(), &metadata()).unwrap().outcome,
                ApplyOutcome::Applied,
            );
            for (storage_key, expected) in keys.iter().zip(&values) {
                prop_assert_eq!(storage.get(storage_key).unwrap(), Some(expected.clone()));
            }
            let overwrite = PreparedAtomicBatch::new(
                "overwrite".into(),
                b"tenant/overwrite".to_vec(),
                vec![Precondition {
                    storage_key: keys[0].clone(),
                    expected: ExpectedValue::Missing,
                }],
                vec![Mutation::Put {
                    storage_key: keys[0].clone(),
                    value: b"changed".to_vec(),
                }],
                Vec::new(),
            );
            let overwrite_outcome =
                storage.apply(&overwrite, &limits(), &metadata()).unwrap().outcome;
            prop_assert!(
                matches!(overwrite_outcome, ApplyOutcome::PreconditionFailed { .. }),
                "append-only overwrite unexpectedly succeeded",
            );
            prop_assert_eq!(storage.get(&keys[0]).unwrap(), Some(values[0].clone()));
        }

        // Feature: rust-bpm-platform, Property 28: idempotency key yields one effective command
        #[test]
        fn duplicate_idempotency_scope_returns_the_original_result(
            repeats in 1_u8..24,
            value in proptest::collection::vec(any::<u8>(), 0..128),
        ) {
            let storage = InMemoryAtomicStateStorage::default();
            let event_key = key("events", b"tenant/instance/1");
            let batch = PreparedAtomicBatch::new(
                "command".into(),
                b"tenant/actor/idempotency".to_vec(),
                vec![Precondition {
                    storage_key: event_key.clone(),
                    expected: ExpectedValue::Missing,
                }],
                vec![Mutation::Put {
                    storage_key: event_key.clone(),
                    value: value.clone(),
                }],
                b"receipt".to_vec(),
            );
            let first = storage.apply(&batch, &limits(), &metadata()).unwrap();
            prop_assert_eq!(first.outcome, ApplyOutcome::Applied);
            for _ in 0..repeats {
                let duplicate = storage.apply(&batch, &limits(), &metadata()).unwrap();
                prop_assert_eq!(duplicate.outcome, ApplyOutcome::Duplicate);
                prop_assert_eq!(&duplicate.response_payload, &first.response_payload);
            }
            prop_assert_eq!(storage.get(&event_key).unwrap(), Some(value));
        }

        // Feature: rust-bpm-platform, Property 29: duplicate event identifiers apply once
        #[test]
        fn duplicate_event_storage_identity_is_rejected(
            event_suffix in "[a-z][a-z0-9]{0,12}",
            first_value in proptest::collection::vec(any::<u8>(), 0..64),
            duplicate_value in proptest::collection::vec(any::<u8>(), 0..64),
        ) {
            let storage = InMemoryAtomicStateStorage::default();
            let event_key = key("events", format!("event-{event_suffix}").as_bytes());
            let make_batch = |command: &str, scope: &[u8], value: Vec<u8>| PreparedAtomicBatch::new(
                command.into(),
                scope.to_vec(),
                vec![Precondition {
                    storage_key: event_key.clone(),
                    expected: ExpectedValue::Missing,
                }],
                vec![Mutation::Put {
                    storage_key: event_key.clone(),
                    value,
                }],
                Vec::new(),
            );
            let first = make_batch("first", b"first-scope", first_value.clone());
            let duplicate = make_batch("duplicate", b"duplicate-scope", duplicate_value);
            prop_assert_eq!(
                storage.apply(&first, &limits(), &metadata()).unwrap().outcome,
                ApplyOutcome::Applied,
            );
            let duplicate_outcome =
                storage.apply(&duplicate, &limits(), &metadata()).unwrap().outcome;
            prop_assert!(
                matches!(duplicate_outcome, ApplyOutcome::PreconditionFailed { .. }),
                "duplicate event identity unexpectedly applied",
            );
            prop_assert_eq!(storage.get(&event_key).unwrap(), Some(first_value));
        }

        // Feature: rust-bpm-platform, Property 30: optimistic locking admits exactly one contender
        #[test]
        fn concurrent_expected_version_updates_have_one_winner(
            left in proptest::collection::vec(any::<u8>(), 0..64),
            right in proptest::collection::vec(any::<u8>(), 0..64),
        ) {
            let storage = InMemoryAtomicStateStorage::default();
            let state_key = key("stream_meta", b"tenant/instance");
            let seed = PreparedAtomicBatch::new(
                "seed".into(),
                b"seed".to_vec(),
                Vec::new(),
                vec![Mutation::Put {
                    storage_key: state_key.clone(),
                    value: b"version-1".to_vec(),
                }],
                Vec::new(),
            );
            storage.apply(&seed, &limits(), &metadata()).unwrap();
            let expected = ExpectedValue::Digest(value_digest(b"version-1"));
            let contender = |command: &str, value: Vec<u8>| PreparedAtomicBatch::new(
                command.into(),
                command.as_bytes().to_vec(),
                vec![Precondition {
                    storage_key: state_key.clone(),
                    expected: expected.clone(),
                }],
                vec![Mutation::Put {
                    storage_key: state_key.clone(),
                    value,
                }],
                Vec::new(),
            );
            let barrier = Arc::new(std::sync::Barrier::new(3));
            let handles = [
                ("left", left),
                ("right", right),
            ].into_iter().map(|(command, value)| {
                let storage = storage.clone();
                let batch = contender(command, value);
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    storage.apply(&batch, &limits(), &metadata()).unwrap().outcome
                })
            }).collect::<Vec<_>>();
            barrier.wait();
            let outcomes = handles.into_iter()
                .map(|handle| handle.join().unwrap())
                .collect::<Vec<_>>();
            prop_assert_eq!(
                outcomes.iter().filter(|outcome| **outcome == ApplyOutcome::Applied).count(),
                1,
            );
            prop_assert_eq!(
                outcomes.iter().filter(|outcome| matches!(
                    outcome,
                    ApplyOutcome::PreconditionFailed { .. }
                )).count(),
                1,
            );
        }
    }
}
