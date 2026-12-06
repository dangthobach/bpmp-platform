use std::collections::BTreeMap;

use bpmp_domain_core::{InstanceId, ProjectId, TenantId, WorkflowType, WorkflowVersion};
use bpmp_engine::{
    BatchOperationError, BatchOperationItemReceipt, BatchOperationKind, BatchOperationRecord,
    BatchOperationStatus, BatchOperationStorePort,
};
use bpmp_payload_crypto::PayloadCryptoPort;
use bpmp_raft_state_machine::PreparedAtomicBatch;
use rocksdb::{Direction, IteratorMode};
use serde::{Deserialize, Serialize};

use super::keys::{cf, put_mutation};
use super::{BATCH_OPERATIONS_CF, RocksDbWorkflowStore};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredBatchItemReceipt {
    instance_id: String,
    succeeded: bool,
    error: Option<String>,
    processed_at_epoch_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredBatchRecord {
    batch_id: String,
    tenant_id: String,
    project_id: String,
    kind: String,
    status: String,
    instance_ids: Vec<String>,
    workflow_type: Option<String>,
    target_workflow_version: Option<String>,
    activity_mappings: BTreeMap<String, String>,
    signal_ref: Option<String>,
    reason: String,
    created_at_epoch_ms: u64,
    updated_at_epoch_ms: u64,
    receipts: Vec<StoredBatchItemReceipt>,
}

fn batch_key(tenant_id: &TenantId, project_id: &ProjectId, batch_id: &str) -> Vec<u8> {
    format!("{tenant_id}\0{project_id}\0{batch_id}").into_bytes()
}

fn batch_prefix(tenant_id: &TenantId, project_id: &ProjectId) -> Vec<u8> {
    format!("{tenant_id}\0{project_id}\0").into_bytes()
}

fn kind_to_str(kind: BatchOperationKind) -> &'static str {
    match kind {
        BatchOperationKind::Cancel => "CANCEL",
        BatchOperationKind::Suspend => "SUSPEND",
        BatchOperationKind::Resume => "RESUME",
        BatchOperationKind::Migrate => "MIGRATE",
        BatchOperationKind::Signal => "SIGNAL",
    }
}

fn str_to_kind(value: &str) -> Result<BatchOperationKind, BatchOperationError> {
    match value {
        "CANCEL" => Ok(BatchOperationKind::Cancel),
        "SUSPEND" => Ok(BatchOperationKind::Suspend),
        "RESUME" => Ok(BatchOperationKind::Resume),
        "MIGRATE" => Ok(BatchOperationKind::Migrate),
        "SIGNAL" => Ok(BatchOperationKind::Signal),
        other => Err(BatchOperationError::Store(format!(
            "unknown stored batch kind: {other}"
        ))),
    }
}

fn status_to_str(status: BatchOperationStatus) -> &'static str {
    match status {
        BatchOperationStatus::Pending => "PENDING",
        BatchOperationStatus::Running => "RUNNING",
        BatchOperationStatus::Completed => "COMPLETED",
        BatchOperationStatus::PartiallyFailed => "PARTIALLY_FAILED",
        BatchOperationStatus::Cancelled => "CANCELLED",
    }
}

fn str_to_status(value: &str) -> Result<BatchOperationStatus, BatchOperationError> {
    match value {
        "PENDING" => Ok(BatchOperationStatus::Pending),
        "RUNNING" => Ok(BatchOperationStatus::Running),
        "COMPLETED" => Ok(BatchOperationStatus::Completed),
        "PARTIALLY_FAILED" => Ok(BatchOperationStatus::PartiallyFailed),
        "CANCELLED" => Ok(BatchOperationStatus::Cancelled),
        other => Err(BatchOperationError::Store(format!(
            "unknown stored batch status: {other}"
        ))),
    }
}

fn to_stored(record: &BatchOperationRecord) -> StoredBatchRecord {
    StoredBatchRecord {
        batch_id: record.batch_id.clone(),
        tenant_id: record.tenant_id.to_string(),
        project_id: record.project_id.to_string(),
        kind: kind_to_str(record.kind).to_owned(),
        status: status_to_str(record.status).to_owned(),
        instance_ids: record.instance_ids.iter().map(ToString::to_string).collect(),
        workflow_type: record.workflow_type.as_ref().map(ToString::to_string),
        target_workflow_version: record
            .target_workflow_version
            .as_ref()
            .map(ToString::to_string),
        activity_mappings: record.activity_mappings.clone(),
        signal_ref: record.signal_ref.clone(),
        reason: record.reason.clone(),
        created_at_epoch_ms: record.created_at_epoch_ms,
        updated_at_epoch_ms: record.updated_at_epoch_ms,
        receipts: record
            .receipts
            .iter()
            .map(|r| StoredBatchItemReceipt {
                instance_id: r.instance_id.to_string(),
                succeeded: r.succeeded,
                error: r.error.clone(),
                processed_at_epoch_ms: r.processed_at_epoch_ms,
            })
            .collect(),
    }
}

fn from_stored(stored: StoredBatchRecord) -> Result<BatchOperationRecord, BatchOperationError> {
    let tenant_id = TenantId::new(stored.tenant_id)
        .map_err(|err| BatchOperationError::Store(err.to_string()))?;
    let project_id = ProjectId::new(stored.project_id)
        .map_err(|err| BatchOperationError::Store(err.to_string()))?;
    let instance_ids = stored
        .instance_ids
        .into_iter()
        .map(|id| {
            InstanceId::new(id).map_err(|err| BatchOperationError::Store(err.to_string()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let workflow_type = stored
        .workflow_type
        .map(|wt| {
            WorkflowType::new(wt).map_err(|err| BatchOperationError::Store(err.to_string()))
        })
        .transpose()?;
    let target_workflow_version = stored
        .target_workflow_version
        .map(|wv| {
            WorkflowVersion::new(wv).map_err(|err| BatchOperationError::Store(err.to_string()))
        })
        .transpose()?;
    let receipts = stored
        .receipts
        .into_iter()
        .map(|r| {
            Ok(BatchOperationItemReceipt {
                instance_id: InstanceId::new(r.instance_id)
                    .map_err(|err| BatchOperationError::Store(err.to_string()))?,
                succeeded: r.succeeded,
                error: r.error,
                processed_at_epoch_ms: r.processed_at_epoch_ms,
            })
        })
        .collect::<Result<Vec<_>, BatchOperationError>>()?;
    Ok(BatchOperationRecord {
        batch_id: stored.batch_id,
        tenant_id,
        project_id,
        kind: str_to_kind(&stored.kind)?,
        status: str_to_status(&stored.status)?,
        instance_ids,
        workflow_type,
        target_workflow_version,
        activity_mappings: stored.activity_mappings,
        signal_ref: stored.signal_ref,
        reason: stored.reason,
        created_at_epoch_ms: stored.created_at_epoch_ms,
        updated_at_epoch_ms: stored.updated_at_epoch_ms,
        receipts,
    })
}

impl<C: PayloadCryptoPort> RocksDbWorkflowStore<C> {
    /// Prepares a Raft-replicated write batch for persisting a batch operation record.
    ///
    /// # Errors
    ///
    /// Returns [`BatchOperationError`] when serialization or batch creation fails.
    pub fn prepare_save_batch_operation(
        &self,
        record: &BatchOperationRecord,
    ) -> Result<PreparedAtomicBatch, BatchOperationError> {
        let key = batch_key(&record.tenant_id, &record.project_id, &record.batch_id);
        let value = serde_json::to_vec(&to_stored(record))
            .map_err(|err| BatchOperationError::Store(err.to_string()))?;
        let command_id = format!(
            "batch:{}:{}:{}:{}",
            record.tenant_id, record.project_id, record.batch_id, record.updated_at_epoch_ms
        );
        PreparedAtomicBatch::new(
            command_id,
            Vec::new(),
            vec![put_mutation(BATCH_OPERATIONS_CF, key, value)],
        )
        .map_err(|err| BatchOperationError::Store(err.to_string()))
    }
}

impl<C: PayloadCryptoPort> BatchOperationStorePort for RocksDbWorkflowStore<C> {
    fn create_batch(
        &self,
        record: BatchOperationRecord,
    ) -> Result<(BatchOperationRecord, bool), BatchOperationError> {
        if record.batch_id.trim().is_empty() {
            return Err(BatchOperationError::InvalidField("batch_id"));
        }
        let handle = cf(&self.db, BATCH_OPERATIONS_CF)
            .map_err(|err| BatchOperationError::Store(err.to_string()))?;
        let key = batch_key(&record.tenant_id, &record.project_id, &record.batch_id);
        if let Some(existing) = self
            .db
            .get_cf(&handle, &key)
            .map_err(|err| BatchOperationError::Store(err.to_string()))?
        {
            let stored: StoredBatchRecord = serde_json::from_slice(&existing)
                .map_err(|err| BatchOperationError::Store(err.to_string()))?;
            return Ok((from_stored(stored)?, true));
        }
        let value = serde_json::to_vec(&to_stored(&record))
            .map_err(|err| BatchOperationError::Store(err.to_string()))?;
        self.db
            .put_cf(&handle, &key, &value)
            .map_err(|err| BatchOperationError::Store(err.to_string()))?;
        Ok((record, false))
    }

    fn get_batch(
        &self,
        tenant_id: &TenantId,
        project_id: &ProjectId,
        batch_id: &str,
    ) -> Result<BatchOperationRecord, BatchOperationError> {
        let handle = cf(&self.db, BATCH_OPERATIONS_CF)
            .map_err(|err| BatchOperationError::Store(err.to_string()))?;
        let key = batch_key(tenant_id, project_id, batch_id);
        let Some(bytes) = self
            .db
            .get_cf(&handle, &key)
            .map_err(|err| BatchOperationError::Store(err.to_string()))?
        else {
            return Err(BatchOperationError::NotFound);
        };
        let stored: StoredBatchRecord = serde_json::from_slice(&bytes)
            .map_err(|err| BatchOperationError::Store(err.to_string()))?;
        from_stored(stored)
    }

    fn list_batches(
        &self,
        tenant_id: &TenantId,
        project_id: &ProjectId,
        limit: usize,
    ) -> Result<Vec<BatchOperationRecord>, BatchOperationError> {
        let handle = cf(&self.db, BATCH_OPERATIONS_CF)
            .map_err(|err| BatchOperationError::Store(err.to_string()))?;
        let prefix = batch_prefix(tenant_id, project_id);
        let iter = self.db.iterator_cf(
            &handle,
            IteratorMode::From(&prefix, Direction::Forward),
        );
        let max_items = limit.clamp(1, 200);
        let mut results = Vec::new();
        for entry in iter {
            let (key, value) =
                entry.map_err(|err| BatchOperationError::Store(err.to_string()))?;
            if !key.starts_with(&prefix) {
                break;
            }
            let stored: StoredBatchRecord = serde_json::from_slice(&value)
                .map_err(|err| BatchOperationError::Store(err.to_string()))?;
            results.push(from_stored(stored)?);
            if results.len() >= max_items {
                break;
            }
        }
        Ok(results)
    }

    fn save_batch(&self, record: BatchOperationRecord) -> Result<(), BatchOperationError> {
        let handle = cf(&self.db, BATCH_OPERATIONS_CF)
            .map_err(|err| BatchOperationError::Store(err.to_string()))?;
        let key = batch_key(&record.tenant_id, &record.project_id, &record.batch_id);
        let value = serde_json::to_vec(&to_stored(&record))
            .map_err(|err| BatchOperationError::Store(err.to_string()))?;
        self.db
            .put_cf(&handle, &key, &value)
            .map_err(|err| BatchOperationError::Store(err.to_string()))
    }
}
