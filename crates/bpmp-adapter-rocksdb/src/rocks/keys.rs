use bpmp_domain_core::{ActorId, CommandId, IdempotencyKey, InstanceId, TenantId};
use bpmp_engine::{OutboxError, RemoteTaskError, StoreError};
use bpmp_raft_state_machine::{
    ApplyOutcome, ApplyResponse, AtomicStorageError, ExpectedValue, Mutation, Precondition,
    PreparedAtomicBatch, StateMachineMetadata, StorageKey, value_digest,
};
use rocksdb::{DB, WriteBatch, WriteOptions};

use super::{
    OUTBOX_CF, OUTBOX_META_CF, RAFT_STATE_META_CF, RAFT_STATE_METADATA_KEY,
    REMOTE_TASK_LEASE_INDEX_CF, REMOTE_TASK_READY_INDEX_CF, REMOTE_TASKS_CF, STREAM_META_CF,
};

pub(super) fn read_u64_value(db: &DB, family: &str, key: &[u8]) -> Result<u64, StoreError> {
    let value = db.get_cf(cf(db, family)?, key).map_err(unavailable)?;
    decode_u64_value(value.as_deref()).map_err(StoreError::CorruptData)
}

pub(super) fn read_outbox_u64(db: &DB, key: &[u8]) -> Result<u64, OutboxError> {
    let value = db
        .get_cf(outbox_meta_cf(db)?, key)
        .map_err(outbox_unavailable)?;
    decode_u64_value(value.as_deref()).map_err(OutboxError::StoreUnavailable)
}

pub(super) fn read_meta_u64(db: &DB, column_family: &str, key: &[u8]) -> Result<u64, String> {
    let family = cf(db, column_family).map_err(|error| error.to_string())?;
    let value = db.get_cf(family, key).map_err(|error| error.to_string())?;
    decode_u64_value(value.as_deref())
}

pub(super) fn decode_u64_value(value: Option<&[u8]>) -> Result<u64, String> {
    let Some(value) = value else {
        return Ok(0);
    };
    let bytes: [u8; 8] = value
        .try_into()
        .map_err(|_| "invalid durable u64 value".to_owned())?;
    Ok(u64::from_be_bytes(bytes))
}

pub(super) fn decode_outbox_cursor(key: &[u8]) -> Result<u64, OutboxError> {
    let bytes: [u8; 8] = key
        .try_into()
        .map_err(|_| OutboxError::StoreUnavailable("invalid outbox cursor key".into()))?;
    Ok(u64::from_be_bytes(bytes))
}

pub(super) fn outbox_cf(db: &DB) -> Result<&rocksdb::ColumnFamily, OutboxError> {
    outbox_named_cf(db, OUTBOX_CF)
}

pub(super) fn outbox_meta_cf(db: &DB) -> Result<&rocksdb::ColumnFamily, OutboxError> {
    outbox_named_cf(db, OUTBOX_META_CF)
}

pub(super) fn outbox_named_cf<'a>(db: &'a DB, name: &str) -> Result<&'a rocksdb::ColumnFamily, OutboxError> {
    db.cf_handle(name).ok_or_else(|| {
        OutboxError::StoreUnavailable(format!("missing RocksDB column family {name}"))
    })
}

#[allow(clippy::needless_pass_by_value)]
pub(super) fn outbox_unavailable(error: rocksdb::Error) -> OutboxError {
    OutboxError::StoreUnavailable(error.to_string())
}


pub(super) fn raft_storage_key(column_family: &str, key: Vec<u8>) -> StorageKey {
    StorageKey {
        column_family: column_family.into(),
        key,
    }
}

pub(super) fn add_missing_precondition(
    preconditions: &mut Vec<bpmp_raft_state_machine::Precondition>,
    column_family: &str,
    key: Vec<u8>,
) {
    preconditions.push(bpmp_raft_state_machine::Precondition {
        storage_key: raft_storage_key(column_family, key),
        expected: ExpectedValue::Missing,
    });
}

pub(super) fn add_current_value_precondition(
    preconditions: &mut Vec<bpmp_raft_state_machine::Precondition>,
    column_family: &str,
    key: Vec<u8>,
    expected: Option<&[u8]>,
) {
    preconditions.push(bpmp_raft_state_machine::Precondition {
        storage_key: raft_storage_key(column_family, key),
        expected: expected.map_or(ExpectedValue::Missing, |value| {
            ExpectedValue::Digest(value_digest(value))
        }),
    });
}

pub(super) fn add_current_db_precondition(
    db: &DB,
    preconditions: &mut Vec<bpmp_raft_state_machine::Precondition>,
    column_family: &str,
    key: Vec<u8>,
) -> Result<(), StoreError> {
    let current = db
        .get_cf(cf(db, column_family)?, &key)
        .map_err(unavailable)?;
    preconditions.push(bpmp_raft_state_machine::Precondition {
        storage_key: raft_storage_key(column_family, key),
        expected: current.as_deref().map_or(ExpectedValue::Missing, |value| {
            ExpectedValue::Digest(value_digest(value))
        }),
    });
    Ok(())
}


pub(super) fn read_version(db: &DB, tenant: &TenantId, instance: &InstanceId) -> Result<u64, StoreError> {
    let value = db
        .get_cf(cf(db, STREAM_META_CF)?, stream_meta_key(tenant, instance))
        .map_err(unavailable)?;
    let Some(value) = value else {
        return Ok(0);
    };
    let bytes: [u8; 8] = value
        .as_slice()
        .try_into()
        .map_err(|_| StoreError::CorruptData("invalid stream version".into()))?;
    Ok(u64::from_be_bytes(bytes))
}

pub(super) fn cf<'a>(db: &'a DB, name: &str) -> Result<&'a rocksdb::ColumnFamily, StoreError> {
    db.cf_handle(name)
        .ok_or_else(|| StoreError::Unavailable(format!("missing RocksDB column family {name}")))
}

pub(super) fn stream_prefix(tenant: &TenantId, instance: &InstanceId) -> Vec<u8> {
    let mut key = Vec::new();
    push_component(&mut key, tenant.as_str());
    push_component(&mut key, instance.as_str());
    key
}

pub(super) fn event_storage_key(tenant: &TenantId, instance: &InstanceId, sequence: u64) -> Vec<u8> {
    let mut key = stream_prefix(tenant, instance);
    key.extend_from_slice(&sequence.to_be_bytes());
    key
}


pub(super) fn remote_task_storage_key(tenant_id: &TenantId, task_id: &str) -> Vec<u8> {
    let mut key = Vec::new();
    push_component(&mut key, tenant_id.as_str());
    push_component(&mut key, task_id);
    key
}

pub(super) fn remote_task_due_index_key(due_at_epoch_ms: u64, storage_key: &[u8]) -> Vec<u8> {
    let mut key = Vec::with_capacity(8 + storage_key.len());
    key.extend_from_slice(&due_at_epoch_ms.to_be_bytes());
    key.extend_from_slice(storage_key);
    key
}

pub(super) fn split_remote_due_index_key(key: &[u8]) -> Result<(u64, &[u8]), RemoteTaskError> {
    let (due, storage_key) = key
        .split_at_checked(8)
        .ok_or_else(|| RemoteTaskError::Store("remote task index key is malformed".into()))?;
    let due = <[u8; 8]>::try_from(due)
        .map(u64::from_be_bytes)
        .map_err(|_| RemoteTaskError::Store("remote task due time is malformed".into()))?;
    if storage_key.is_empty() {
        return Err(RemoteTaskError::Store(
            "remote task index has an empty storage key".into(),
        ));
    }
    Ok((due, storage_key))
}

pub(super) fn remote_operation_scope(operation: &[u8], storage_key: &[u8], generation: u64) -> Vec<u8> {
    let mut scope = Vec::with_capacity(operation.len() + storage_key.len() + 10);
    scope.extend_from_slice(b"remote-task\0");
    scope.extend_from_slice(operation);
    scope.push(0);
    scope.extend_from_slice(storage_key);
    scope.extend_from_slice(&generation.to_be_bytes());
    scope
}

pub(super) fn missing_precondition(column_family: &str, key: Vec<u8>) -> Precondition {
    Precondition {
        storage_key: StorageKey {
            column_family: column_family.into(),
            key,
        },
        expected: ExpectedValue::Missing,
    }
}

pub(super) fn digest_precondition(column_family: &str, key: Vec<u8>, value: &[u8]) -> Precondition {
    Precondition {
        storage_key: StorageKey {
            column_family: column_family.into(),
            key,
        },
        expected: ExpectedValue::Digest(value_digest(value)),
    }
}

pub(super) fn put_mutation(column_family: &str, key: Vec<u8>, value: Vec<u8>) -> Mutation {
    Mutation::Put {
        storage_key: StorageKey {
            column_family: column_family.into(),
            key,
        },
        value,
    }
}

pub(super) fn delete_mutation(column_family: &str, key: Vec<u8>) -> Mutation {
    Mutation::Delete {
        storage_key: StorageKey {
            column_family: column_family.into(),
            key,
        },
    }
}

pub(super) fn remote_tasks_cf(db: &DB) -> Result<&rocksdb::ColumnFamily, RemoteTaskError> {
    remote_named_cf(db, REMOTE_TASKS_CF)
}

pub(super) fn remote_task_ready_index_cf(db: &DB) -> Result<&rocksdb::ColumnFamily, RemoteTaskError> {
    remote_named_cf(db, REMOTE_TASK_READY_INDEX_CF)
}

pub(super) fn remote_task_lease_index_cf(db: &DB) -> Result<&rocksdb::ColumnFamily, RemoteTaskError> {
    remote_named_cf(db, REMOTE_TASK_LEASE_INDEX_CF)
}

pub(super) fn remote_named_cf<'a>(
    db: &'a DB,
    name: &str,
) -> Result<&'a rocksdb::ColumnFamily, RemoteTaskError> {
    db.cf_handle(name)
        .ok_or_else(|| RemoteTaskError::Store(format!("missing RocksDB column family {name}")))
}

#[allow(clippy::needless_pass_by_value)]
pub(super) fn remote_store_error(error: rocksdb::Error) -> RemoteTaskError {
    RemoteTaskError::Store(error.to_string())
}

pub(super) fn sequence_from_event_key(prefix: &[u8], key: &[u8]) -> Result<u64, StoreError> {
    let sequence = key
        .strip_prefix(prefix)
        .and_then(|suffix| <&[u8; 8]>::try_from(suffix).ok())
        .ok_or_else(|| StoreError::CorruptData("invalid event storage key".into()))?;
    Ok(u64::from_be_bytes(*sequence))
}

pub(super) fn snapshot_storage_key(tenant: &TenantId, instance: &InstanceId) -> Vec<u8> {
    let mut key = Vec::from(b"snapshot\0".as_slice());
    key.extend_from_slice(&stream_prefix(tenant, instance));
    key
}

pub(super) fn stream_meta_key(tenant: &TenantId, instance: &InstanceId) -> Vec<u8> {
    stream_prefix(tenant, instance)
}

pub(super) fn dedup_storage_key(tenant: &TenantId, event_id: &str) -> Vec<u8> {
    let mut key = Vec::new();
    push_component(&mut key, tenant.as_str());
    push_component(&mut key, event_id);
    key
}

pub(super) fn idempotency_storage_key(
    tenant: &TenantId,
    actor: &ActorId,
    idempotency_key: &IdempotencyKey,
) -> Vec<u8> {
    let mut key = Vec::new();
    push_component(&mut key, tenant.as_str());
    push_component(&mut key, actor.as_str());
    push_component(&mut key, idempotency_key.as_str());
    key
}

pub(super) fn authorization_audit_storage_key(tenant: &TenantId, command: &CommandId) -> Vec<u8> {
    let mut key = Vec::new();
    push_component(&mut key, tenant.as_str());
    push_component(&mut key, command.as_str());
    key
}

pub(super) const TTL_KIND_IDEMPOTENCY: u8 = 1;
pub(super) const TTL_KIND_DEDUP: u8 = 2;
pub(super) const TTL_KIND_BOUNDARY_SIGNAL: u8 = 3;

pub(super) fn completed_instance_index_key(
    completed_at_epoch_ms: u64,
    stream_prefix: &[u8],
) -> Vec<u8> {
    let mut key = Vec::with_capacity(8 + stream_prefix.len());
    key.extend_from_slice(&completed_at_epoch_ms.to_be_bytes());
    key.extend_from_slice(stream_prefix);
    key
}

pub(super) fn split_completed_instance_index_key(key: &[u8]) -> Result<(u64, &[u8]), StoreError> {
    let (ts_bytes, prefix) = key
        .split_at_checked(8)
        .ok_or_else(|| StoreError::CorruptData("completed instance index key too short".into()))?;
    let ts = <[u8; 8]>::try_from(ts_bytes)
        .map(u64::from_be_bytes)
        .map_err(|_| StoreError::CorruptData("invalid completed timestamp".into()))?;
    if prefix.is_empty() {
        return Err(StoreError::CorruptData(
            "completed instance index key missing stream prefix".into(),
        ));
    }
    Ok((ts, prefix))
}

pub(super) fn lifecycle_ttl_index_key(
    kind: u8,
    recorded_at_epoch_ms: u64,
    target_key: &[u8],
) -> Vec<u8> {
    let mut key = Vec::with_capacity(9 + target_key.len());
    key.push(kind);
    key.extend_from_slice(&recorded_at_epoch_ms.to_be_bytes());
    key.extend_from_slice(target_key);
    key
}

pub(super) fn split_lifecycle_ttl_index_key(key: &[u8]) -> Result<(u8, u64, &[u8]), StoreError> {
    let (header, target_key) = key
        .split_at_checked(9)
        .ok_or_else(|| StoreError::CorruptData("lifecycle TTL index key too short".into()))?;
    let kind = header[0];
    let ts = <[u8; 8]>::try_from(&header[1..9])
        .map(u64::from_be_bytes)
        .map_err(|_| StoreError::CorruptData("invalid lifecycle TTL timestamp".into()))?;
    if target_key.is_empty() {
        return Err(StoreError::CorruptData(
            "lifecycle TTL index key missing target key".into(),
        ));
    }
    Ok((kind, ts, target_key))
}

pub(super) fn parse_stream_prefix(prefix: &[u8]) -> Result<(String, String), StoreError> {
    let (tenant, rest) = take_component(prefix)?;
    let (instance, tail) = take_component(rest)?;
    if !tail.is_empty() {
        return Err(StoreError::CorruptData(
            "stream prefix has trailing bytes".into(),
        ));
    }
    Ok((tenant, instance))
}

fn take_component(input: &[u8]) -> Result<(String, &[u8]), StoreError> {
    let (len_bytes, rest) = input
        .split_at_checked(4)
        .ok_or_else(|| StoreError::CorruptData("stream prefix component length truncated".into()))?;
    let len = usize::try_from(u32::from_be_bytes(
        len_bytes
            .try_into()
            .map_err(|_| StoreError::CorruptData("invalid component length".into()))?,
    ))
    .map_err(|_| StoreError::CorruptData("component length exceeds usize".into()))?;
    let (value_bytes, tail) = rest
        .split_at_checked(len)
        .ok_or_else(|| StoreError::CorruptData("stream prefix component body truncated".into()))?;
    let value = std::str::from_utf8(value_bytes)
        .map_err(|_| StoreError::CorruptData("stream prefix component is not UTF-8".into()))?;
    Ok((value.to_owned(), tail))
}

pub(super) fn push_component(key: &mut Vec<u8>, value: &str) {
    let length = u32::try_from(value.len()).unwrap_or(u32::MAX);
    key.extend_from_slice(&length.to_be_bytes());
    key.extend_from_slice(value.as_bytes());
}

#[allow(clippy::needless_pass_by_value)]
pub(super) fn unavailable(error: rocksdb::Error) -> StoreError {
    StoreError::Unavailable(error.to_string())
}

pub(super) fn raft_cf<'a>(db: &'a DB, name: &str) -> Result<&'a rocksdb::ColumnFamily, AtomicStorageError> {
    db.cf_handle(name)
        .ok_or_else(|| AtomicStorageError(format!("missing RocksDB column family {name}")))
}

pub(super) fn put_raft_state_metadata(
    db: &DB,
    batch: &mut WriteBatch,
    metadata: &StateMachineMetadata,
) -> Result<(), AtomicStorageError> {
    let bytes =
        serde_json::to_vec(metadata).map_err(|error| AtomicStorageError(error.to_string()))?;
    batch.put_cf(
        raft_cf(db, RAFT_STATE_META_CF)?,
        RAFT_STATE_METADATA_KEY,
        bytes,
    );
    Ok(())
}

pub(super) fn sync_raft_write(db: &DB, batch: WriteBatch) -> Result<(), AtomicStorageError> {
    let mut options = WriteOptions::default();
    options.set_sync(true);
    db.write_opt(batch, &options).map_err(raft_unavailable)
}

#[allow(clippy::needless_pass_by_value)]
pub(super) fn raft_unavailable(error: rocksdb::Error) -> AtomicStorageError {
    AtomicStorageError(error.to_string())
}

#[allow(clippy::needless_pass_by_value)]
pub(super) fn raft_lock_error<T>(error: std::sync::PoisonError<T>) -> AtomicStorageError {
    AtomicStorageError(error.to_string())
}

pub(super) fn raft_rejected(batch: &PreparedAtomicBatch, reason: String) -> ApplyResponse {
    ApplyResponse {
        command_id: batch.command_id.clone(),
        batch_digest: batch.batch_digest,
        outcome: ApplyOutcome::Rejected { reason },
        response_payload: Vec::new(),
    }
}

