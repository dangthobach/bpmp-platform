use std::collections::BTreeSet;
use std::io::{self, Write};
use std::sync::{Arc, Mutex};

use bpmp_contracts::storage::v1::OutboxEntry;
use bpmp_raft_state_machine::{
    ApplyOutcome, ApplyResponse, AtomicStateStorage, AtomicStorageError, ExpectedValue, Mutation,
    PreparedAtomicBatch, StateMachineLimits, StateMachineMetadata, StorageKey, value_digest,
};
use prost::Message;
use rocksdb::{DB, Direction, IteratorMode, WriteBatch};
use serde::ser::{Error as _, SerializeSeq};
use serde::{Deserialize, Serialize};

use super::keys::{
    decode_u64_value, put_raft_state_metadata, raft_cf, raft_lock_error, raft_rejected,
    raft_unavailable, sync_raft_write,
};
use super::{
    OUTBOX_CF, OUTBOX_META_CF, OUTBOX_TAIL_KEY, RAFT_APPLIED_COMMANDS_CF, RAFT_STATE_META_CF,
    RAFT_STATE_METADATA_KEY,
};

#[derive(Clone)]
pub struct RocksDbAtomicStateStorage {
    db: Arc<DB>,
    write_lock: Arc<Mutex<()>>,
    snapshot_column_families: Arc<[String]>,
    max_snapshot_bytes: u64,
}

/// Raw ordered key/value record returned by bounded `RocksDB` scans.
pub type RawKeyValueRecord = (Vec<u8>, Vec<u8>);

impl RocksDbAtomicStateStorage {
    pub(super) fn new(
        db: Arc<DB>,
        write_lock: Arc<Mutex<()>>,
        snapshot_column_families: Arc<[String]>,
        max_snapshot_bytes: u64,
    ) -> Self {
        Self {
            db,
            write_lock,
            snapshot_column_families,
            max_snapshot_bytes,
        }
    }

    /// Reads one record from the replicated authoritative state on this node.
    ///
    /// The column family must belong to the state-machine snapshot set.
    ///
    /// # Errors
    /// Returns [`AtomicStorageError`] when the column family is outside the authoritative set or `RocksDB` fails.
    pub fn get(&self, key: &StorageKey) -> Result<Option<Vec<u8>>, AtomicStorageError> {
        if !self
            .snapshot_column_families
            .iter()
            .any(|name| name == &key.column_family)
        {
            return Err(AtomicStorageError(
                "column family is outside authoritative state".into(),
            ));
        }
        self.db
            .get_cf(raft_cf(&self.db, &key.column_family)?, &key.key)
            .map_err(raft_unavailable)
    }

    /// Reads a bounded, ordered set of authoritative records under a key prefix.
    ///
    /// # Errors
    /// Returns [`AtomicStorageError`] for an invalid scope/bound, an unknown column family, or a `RocksDB` read failure.
    pub fn scan_prefix(
        &self,
        column_family: &str,
        prefix: &[u8],
        limit: usize,
    ) -> Result<Vec<RawKeyValueRecord>, AtomicStorageError> {
        if limit == 0
            || limit > 100_000
            || !self
                .snapshot_column_families
                .iter()
                .any(|name| name == column_family)
        {
            return Err(AtomicStorageError(
                "authoritative scan scope or limit is invalid".into(),
            ));
        }
        let family = raft_cf(&self.db, column_family)?;
        let mut records = Vec::with_capacity(limit.min(1024));
        for item in self
            .db
            .iterator_cf(family, IteratorMode::From(prefix, Direction::Forward))
        {
            let (key, value) = item.map_err(raft_unavailable)?;
            if !key.starts_with(prefix) {
                break;
            }
            if records.len() == limit {
                return Err(AtomicStorageError(
                    "authoritative scan exceeded its record bound".into(),
                ));
            }
            records.push((key.to_vec(), value.to_vec()));
        }
        Ok(records)
    }
}


#[derive(Debug, Serialize, Deserialize)]
struct RocksStateSnapshot {
    column_families: Vec<String>,
    records: Vec<RocksStateSnapshotRecord>,
}

#[derive(Debug, Serialize, Deserialize)]
struct RocksStateSnapshotRecord {
    column_family: String,
    key: Vec<u8>,
    value: Vec<u8>,
}

struct SnapshotRecords<'a, 'db> {
    db: &'a DB,
    snapshot: &'a rocksdb::Snapshot<'db>,
    families: &'a [String],
}

impl Serialize for SnapshotRecords<'_, '_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Record<'a> {
            column_family: &'a str,
            key: &'a [u8],
            value: &'a [u8],
        }
        let mut sequence = serializer.serialize_seq(None)?;
        for name in self.families {
            let family = self
                .db
                .cf_handle(name)
                .ok_or_else(|| S::Error::custom("snapshot column family missing"))?;
            for item in self.snapshot.iterator_cf(family, IteratorMode::Start) {
                let (key, value) = item.map_err(S::Error::custom)?;
                sequence.serialize_element(&Record {
                    column_family: name,
                    key: &key,
                    value: &value,
                })?;
            }
        }
        sequence.end()
    }
}

pub(super) struct BoundedSnapshotWriter {
    pub(super) bytes: Vec<u8>,
    pub(super) limit: u64,
}

impl Write for BoundedSnapshotWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() as u64 > self.limit.saturating_sub(self.bytes.len() as u64) {
            return Err(io::Error::other("snapshot exceeds configured byte limit"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl AtomicStateStorage for RocksDbAtomicStateStorage {
    fn load_metadata(&self) -> Result<StateMachineMetadata, AtomicStorageError> {
        let family = raft_cf(&self.db, RAFT_STATE_META_CF)?;
        self.db
            .get_cf(family, RAFT_STATE_METADATA_KEY)
            .map_err(raft_unavailable)?
            .map_or_else(
                || Ok(StateMachineMetadata::default()),
                |bytes| {
                    serde_json::from_slice(&bytes)
                        .map_err(|error| AtomicStorageError(error.to_string()))
                },
            )
    }

    fn persist_metadata(&self, metadata: &StateMachineMetadata) -> Result<(), AtomicStorageError> {
        let _guard = self.write_lock.lock().map_err(raft_lock_error)?;
        let mut write_batch = WriteBatch::default();
        put_raft_state_metadata(&self.db, &mut write_batch, metadata)?;
        sync_raft_write(&self.db, write_batch)
    }

    fn apply(
        &self,
        batch: &PreparedAtomicBatch,
        limits: &StateMachineLimits,
        metadata: &StateMachineMetadata,
    ) -> Result<ApplyResponse, AtomicStorageError> {
        let _guard = self.write_lock.lock().map_err(raft_lock_error)?;
        let mut write_batch = WriteBatch::default();
        put_raft_state_metadata(&self.db, &mut write_batch, metadata)?;
        if let Err(error) = batch.validate(limits) {
            sync_raft_write(&self.db, write_batch)?;
            return Ok(raft_rejected(batch, error.to_string()));
        }
        let applied_cf = raft_cf(&self.db, RAFT_APPLIED_COMMANDS_CF)?;
        if let Some(bytes) = self
            .db
            .get_cf(applied_cf, &batch.idempotency_scope)
            .map_err(raft_unavailable)?
        {
            let previous: ApplyResponse = serde_json::from_slice(&bytes)
                .map_err(|error| AtomicStorageError(error.to_string()))?;
            if previous.command_id == batch.command_id
                && previous.batch_digest == batch.batch_digest
            {
                sync_raft_write(&self.db, write_batch)?;
                return Ok(ApplyResponse {
                    outcome: ApplyOutcome::Duplicate,
                    ..previous
                });
            }
            sync_raft_write(&self.db, write_batch)?;
            return Ok(raft_rejected(batch, "idempotency-scope-conflict".into()));
        }

        for (index, condition) in batch.preconditions.iter().enumerate() {
            let family = raft_cf(&self.db, &condition.storage_key.column_family)?;
            let actual = self
                .db
                .get_cf(family, &condition.storage_key.key)
                .map_err(raft_unavailable)?;
            let satisfied = match (&condition.expected, actual.as_deref()) {
                (ExpectedValue::Missing, None) => true,
                (ExpectedValue::Digest(expected), Some(value)) => value_digest(value) == *expected,
                _ => false,
            };
            if !satisfied {
                sync_raft_write(&self.db, write_batch)?;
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

        let response = ApplyResponse {
            command_id: batch.command_id.clone(),
            batch_digest: batch.batch_digest,
            outcome: ApplyOutcome::Applied,
            response_payload: batch.response_payload.clone(),
        };
        for mutation in &batch.mutations {
            match mutation {
                Mutation::Put { storage_key, value } => write_batch.put_cf(
                    raft_cf(&self.db, &storage_key.column_family)?,
                    &storage_key.key,
                    value,
                ),
                Mutation::Delete { storage_key } => write_batch.delete_cf(
                    raft_cf(&self.db, &storage_key.column_family)?,
                    &storage_key.key,
                ),
            }
        }
        if !batch.outbox_appends.is_empty() {
            let outbox_cf = raft_cf(&self.db, OUTBOX_CF)?;
            let outbox_meta_cf = raft_cf(&self.db, OUTBOX_META_CF)?;
            let mut outbox_sequence = self
                .db
                .get_cf(outbox_meta_cf, OUTBOX_TAIL_KEY)
                .map_err(raft_unavailable)?
                .map_or(Ok(0_u64), |bytes| {
                    decode_u64_value(Some(bytes.as_slice())).map_err(AtomicStorageError)
                })?;
            for append in &batch.outbox_appends {
                outbox_sequence = outbox_sequence
                    .checked_add(1)
                    .ok_or_else(|| AtomicStorageError("outbox sequence overflow".into()))?;
                let entry = OutboxEntry {
                    tenant_id: append.tenant_id.clone(),
                    instance_id: append.instance_id.clone(),
                    sequence: append.sequence,
                    event_id: append.event_id.clone(),
                    outbox_sequence,
                }
                .encode_to_vec();
                write_batch.put_cf(outbox_cf, outbox_sequence.to_be_bytes(), entry);
            }
            write_batch.put_cf(outbox_meta_cf, OUTBOX_TAIL_KEY, outbox_sequence.to_be_bytes());
        }
        write_batch.put_cf(
            applied_cf,
            &batch.idempotency_scope,
            serde_json::to_vec(&response).map_err(|error| AtomicStorageError(error.to_string()))?,
        );
        sync_raft_write(&self.db, write_batch)?;
        Ok(response)
    }

    fn export_snapshot_with_metadata(
        &self,
    ) -> Result<(Vec<u8>, StateMachineMetadata), AtomicStorageError> {
        #[derive(Serialize)]
        struct Export<'a, 'db> {
            column_families: &'a [String],
            records: SnapshotRecords<'a, 'db>,
        }
        // One MVCC sequence covers every CF and its applied metadata. Export does
        // not hold the write mutex; normal Raft log/apply writes can continue.
        let snapshot = self.db.snapshot();
        let metadata = snapshot
            .get_cf(
                raft_cf(&self.db, RAFT_STATE_META_CF)?,
                RAFT_STATE_METADATA_KEY,
            )
            .map_err(raft_unavailable)?
            .map(|bytes| {
                serde_json::from_slice(&bytes)
                    .map_err(|error| AtomicStorageError(error.to_string()))
            })
            .transpose()?
            .unwrap_or_default();
        let mut writer = BoundedSnapshotWriter {
            bytes: Vec::new(),
            limit: self.max_snapshot_bytes,
        };
        serde_json::to_writer(
            &mut writer,
            &Export {
                column_families: &self.snapshot_column_families,
                records: SnapshotRecords {
                    db: &self.db,
                    snapshot: &snapshot,
                    families: &self.snapshot_column_families,
                },
            },
        )
        .map_err(|error| AtomicStorageError(error.to_string()))?;
        Ok((writer.bytes, metadata))
    }

    fn install_snapshot(
        &self,
        snapshot: &[u8],
        metadata: &StateMachineMetadata,
    ) -> Result<(), AtomicStorageError> {
        if snapshot.len() as u64 > self.max_snapshot_bytes {
            return Err(AtomicStorageError(format!(
                "snapshot exceeds configured byte limit {}",
                self.max_snapshot_bytes
            )));
        }
        let snapshot: RocksStateSnapshot = serde_json::from_slice(snapshot)
            .map_err(|error| AtomicStorageError(error.to_string()))?;
        let configured = self
            .snapshot_column_families
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>();
        let supplied = snapshot
            .column_families
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>();
        if configured != supplied || supplied.len() != snapshot.column_families.len() {
            return Err(AtomicStorageError(
                "snapshot column-family schema mismatch".into(),
            ));
        }
        if snapshot
            .records
            .iter()
            .any(|record| !configured.contains(&record.column_family))
        {
            return Err(AtomicStorageError(
                "snapshot contains an unknown column family".into(),
            ));
        }

        let _guard = self.write_lock.lock().map_err(raft_lock_error)?;
        let mut write_batch = WriteBatch::default();
        let mut current_bytes = 0_u64;
        for family_name in self.snapshot_column_families.iter() {
            let family = raft_cf(&self.db, family_name)?;
            for item in self.db.iterator_cf(family, IteratorMode::Start) {
                let (key, value) = item.map_err(raft_unavailable)?;
                current_bytes = current_bytes
                    .checked_add(key.len() as u64)
                    .and_then(|size| size.checked_add(value.len() as u64))
                    .ok_or_else(|| AtomicStorageError("current state size overflow".into()))?;
                if current_bytes > self.max_snapshot_bytes {
                    return Err(AtomicStorageError(
                        "current state exceeds configured snapshot install bound".into(),
                    ));
                }
                write_batch.delete_cf(family, key);
            }
        }
        for record in snapshot.records {
            write_batch.put_cf(
                raft_cf(&self.db, &record.column_family)?,
                record.key,
                record.value,
            );
        }
        put_raft_state_metadata(&self.db, &mut write_batch, metadata)?;
        sync_raft_write(&self.db, write_batch)
    }
}

