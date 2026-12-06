//! Durable, `(tenant_id, project_id)`-scoped Batch Operations runtime inspired by
//! Flowable's `BatchService`.
//!
//! Every batch operation is strictly isolated by `(tenant_id, project_id)` so a
//! service/project operator can only execute bulk migrations, cancellations,
//! suspensions, resumes, or signal broadcasts against instances within their own
//! project boundary.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use bpmp_domain_core::{InstanceId, ProjectId, TenantId};
use thiserror::Error;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum BatchOperationKind {
    MigrateInstances,
    CancelInstances,
    SuspendInstances,
    ResumeInstances,
    BroadcastSignal,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum BatchOperationStatus {
    Pending,
    Running,
    Completed,
    PartiallyFailed,
    Cancelled,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct BatchOperationItemReceipt {
    pub instance_id: InstanceId,
    pub succeeded: bool,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct BatchOperationRecord {
    pub batch_id: String,
    pub tenant_id: TenantId,
    pub project_id: ProjectId,
    pub kind: BatchOperationKind,
    pub status: BatchOperationStatus,
    pub instance_ids: Vec<InstanceId>,
    pub workflow_type: Option<String>,
    pub target_workflow_version: Option<String>,
    pub activity_mappings: BTreeMap<String, String>,
    pub signal_ref: Option<String>,
    pub reason: Option<String>,
    pub processed_items: u32,
    pub succeeded_items: u32,
    pub failed_items: u32,
    pub created_at_epoch_ms: u64,
    pub updated_at_epoch_ms: u64,
    pub receipts: Vec<BatchOperationItemReceipt>,
}

impl BatchOperationRecord {
    #[must_use]
    pub fn total_items(&self) -> u32 {
        u32::try_from(self.instance_ids.len()).unwrap_or(u32::MAX)
    }
}

#[derive(Debug, Error, Clone, Eq, PartialEq)]
pub enum BatchOperationError {
    #[error("batch operation field is invalid: {0}")]
    InvalidField(&'static str),
    #[error("batch operation {0} was not found in the requested tenant/project scope")]
    NotFound(String),
    #[error("batch operation {0} cannot be transitioned in its current status")]
    InvalidState(String),
    #[error("batch operation storage error: {0}")]
    Storage(String),
}

pub trait BatchOperationStorePort: Send + Sync {
    /// Persists a new batch operation idempotently by `(tenant_id, project_id, batch_id)`.
    ///
    /// # Errors
    ///
    /// Returns [`BatchOperationError`] on invalid scope or storage failures.
    fn create_batch(
        &self,
        record: BatchOperationRecord,
    ) -> Result<(BatchOperationRecord, bool), BatchOperationError>;

    /// Loads a batch operation strictly scoped to `(tenant_id, project_id)`.
    ///
    /// # Errors
    ///
    /// Returns [`BatchOperationError::NotFound`] when missing or owned by another project.
    fn get_batch(
        &self,
        tenant_id: &TenantId,
        project_id: &ProjectId,
        batch_id: &str,
    ) -> Result<BatchOperationRecord, BatchOperationError>;

    /// Lists batch operations strictly scoped to `(tenant_id, project_id)`.
    ///
    /// # Errors
    ///
    /// Returns [`BatchOperationError`] on storage failure.
    fn list_batches(
        &self,
        tenant_id: &TenantId,
        project_id: &ProjectId,
        limit: usize,
    ) -> Result<Vec<BatchOperationRecord>, BatchOperationError>;

    /// Updates a batch operation record.
    ///
    /// # Errors
    ///
    /// Returns [`BatchOperationError`] when missing or storage fails.
    fn save_batch(&self, record: BatchOperationRecord) -> Result<(), BatchOperationError>;
}

pub trait BatchItemExecutorPort: Send + Sync {
    /// Executes one item of a batch operation within `(tenant_id, project_id)`.
    fn execute_item(
        &self,
        batch: &BatchOperationRecord,
        instance_id: &InstanceId,
    ) -> Result<(), String>;
}

#[derive(Default)]
pub struct InMemoryBatchOperationStore {
    batches: RwLock<BTreeMap<(String, String, String), BatchOperationRecord>>,
}

impl InMemoryBatchOperationStore {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl BatchOperationStorePort for InMemoryBatchOperationStore {
    fn create_batch(
        &self,
        record: BatchOperationRecord,
    ) -> Result<(BatchOperationRecord, bool), BatchOperationError> {
        let key = (
            record.tenant_id.as_str().to_owned(),
            record.project_id.as_str().to_owned(),
            record.batch_id.clone(),
        );
        let mut guard = self
            .batches
            .write()
            .map_err(|_| BatchOperationError::Storage("batch lock poisoned".into()))?;
        if let Some(existing) = guard.get(&key) {
            return Ok((existing.clone(), true));
        }
        guard.insert(key, record.clone());
        Ok((record, false))
    }

    fn get_batch(
        &self,
        tenant_id: &TenantId,
        project_id: &ProjectId,
        batch_id: &str,
    ) -> Result<BatchOperationRecord, BatchOperationError> {
        let key = (
            tenant_id.as_str().to_owned(),
            project_id.as_str().to_owned(),
            batch_id.to_owned(),
        );
        let guard = self
            .batches
            .read()
            .map_err(|_| BatchOperationError::Storage("batch lock poisoned".into()))?;
        guard
            .get(&key)
            .cloned()
            .ok_or_else(|| BatchOperationError::NotFound(batch_id.to_owned()))
    }

    fn list_batches(
        &self,
        tenant_id: &TenantId,
        project_id: &ProjectId,
        limit: usize,
    ) -> Result<Vec<BatchOperationRecord>, BatchOperationError> {
        let guard = self
            .batches
            .read()
            .map_err(|_| BatchOperationError::Storage("batch lock poisoned".into()))?;
        let bounded = limit.clamp(1, 200);
        let items = guard
            .values()
            .filter(|b| b.tenant_id == *tenant_id && b.project_id == *project_id)
            .take(bounded)
            .cloned()
            .collect();
        Ok(items)
    }

    fn save_batch(&self, record: BatchOperationRecord) -> Result<(), BatchOperationError> {
        let key = (
            record.tenant_id.as_str().to_owned(),
            record.project_id.as_str().to_owned(),
            record.batch_id.clone(),
        );
        let mut guard = self
            .batches
            .write()
            .map_err(|_| BatchOperationError::Storage("batch lock poisoned".into()))?;
        if !guard.contains_key(&key) {
            return Err(BatchOperationError::NotFound(record.batch_id));
        }
        guard.insert(key, record);
        Ok(())
    }
}

pub struct BatchOperationCoordinator<S, E> {
    store: Arc<S>,
    executor: Arc<E>,
}

impl<S, E> BatchOperationCoordinator<S, E>
where
    S: BatchOperationStorePort,
    E: BatchItemExecutorPort,
{
    pub const fn new(store: Arc<S>, executor: Arc<E>) -> Self {
        Self { store, executor }
    }

    /// Runs up to `chunk_size` remaining items for a batch operation, persisting durable
    /// per-item receipts and transitioning terminal status deterministically.
    ///
    /// # Errors
    ///
    /// Returns [`BatchOperationError`] if the batch does not exist or cannot be saved.
    pub fn process_chunk(
        &self,
        tenant_id: &TenantId,
        project_id: &ProjectId,
        batch_id: &str,
        chunk_size: usize,
        now_epoch_ms: u64,
    ) -> Result<BatchOperationRecord, BatchOperationError> {
        let mut batch = self.store.get_batch(tenant_id, project_id, batch_id)?;
        if matches!(
            batch.status,
            BatchOperationStatus::Completed
                | BatchOperationStatus::PartiallyFailed
                | BatchOperationStatus::Cancelled
        ) {
            return Ok(batch);
        }
        batch.status = BatchOperationStatus::Running;
        let start = batch.receipts.len();
        let end = (start + chunk_size.max(1)).min(batch.instance_ids.len());
        let slice: Vec<InstanceId> = batch.instance_ids[start..end].to_vec();
        for instance_id in slice {
            match self.executor.execute_item(&batch, &instance_id) {
                Ok(()) => {
                    batch.succeeded_items = batch.succeeded_items.saturating_add(1);
                    batch.receipts.push(BatchOperationItemReceipt {
                        instance_id,
                        succeeded: true,
                        error_message: None,
                    });
                }
                Err(error_message) => {
                    batch.failed_items = batch.failed_items.saturating_add(1);
                    batch.receipts.push(BatchOperationItemReceipt {
                        instance_id,
                        succeeded: false,
                        error_message: Some(error_message),
                    });
                }
            }
            batch.processed_items = batch.processed_items.saturating_add(1);
        }
        batch.updated_at_epoch_ms = now_epoch_ms;
        if batch.receipts.len() >= batch.instance_ids.len() {
            batch.status = if batch.failed_items == 0 {
                BatchOperationStatus::Completed
            } else {
                BatchOperationStatus::PartiallyFailed
            };
        }
        self.store.save_batch(batch.clone())?;
        Ok(batch)
    }

    /// Cancels a pending or running batch operation within `(tenant_id, project_id)`.
    ///
    /// # Errors
    ///
    /// Returns [`BatchOperationError::InvalidState`] if already terminal.
    pub fn cancel_batch(
        &self,
        tenant_id: &TenantId,
        project_id: &ProjectId,
        batch_id: &str,
        now_epoch_ms: u64,
    ) -> Result<BatchOperationRecord, BatchOperationError> {
        let mut batch = self.store.get_batch(tenant_id, project_id, batch_id)?;
        if matches!(
            batch.status,
            BatchOperationStatus::Completed | BatchOperationStatus::PartiallyFailed
        ) {
            return Err(BatchOperationError::InvalidState(batch_id.to_owned()));
        }
        batch.status = BatchOperationStatus::Cancelled;
        batch.updated_at_epoch_ms = now_epoch_ms;
        self.store.save_batch(batch.clone())?;
        Ok(batch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct StubExecutor;
    impl BatchItemExecutorPort for StubExecutor {
        fn execute_item(
            &self,
            _batch: &BatchOperationRecord,
            instance_id: &InstanceId,
        ) -> Result<(), String> {
            if instance_id.as_str() == "inst-bad" {
                return Err("not found".into());
            }
            Ok(())
        }
    }

    #[test]
    fn batch_operations_enforce_tenant_and_project_isolation_and_chunked_receipts() {
        let store = Arc::new(InMemoryBatchOperationStore::new());
        let coordinator = BatchOperationCoordinator::new(Arc::clone(&store), Arc::new(StubExecutor));
        let tenant = TenantId::new("tenant-a").unwrap();
        let proj_sme = ProjectId::new("proj-sme").unwrap();
        let proj_retail = ProjectId::new("proj-retail").unwrap();

        let record = BatchOperationRecord {
            batch_id: "batch-1".into(),
            tenant_id: tenant.clone(),
            project_id: proj_sme.clone(),
            kind: BatchOperationKind::MigrateInstances,
            status: BatchOperationStatus::Pending,
            instance_ids: vec![
                InstanceId::new("inst-1").unwrap(),
                InstanceId::new("inst-bad").unwrap(),
                InstanceId::new("inst-2").unwrap(),
            ],
            workflow_type: Some("loan".into()),
            target_workflow_version: Some("2".into()),
            activity_mappings: BTreeMap::new(),
            signal_ref: None,
            reason: None,
            processed_items: 0,
            succeeded_items: 0,
            failed_items: 0,
            created_at_epoch_ms: 100,
            updated_at_epoch_ms: 100,
            receipts: Vec::new(),
        };

        let (_, dup) = store.create_batch(record.clone()).unwrap();
        assert!(!dup);
        let (_, dup2) = store.create_batch(record).unwrap();
        assert!(dup2);

        // Cross-project lookup must fail closed
        assert!(matches!(
            store.get_batch(&tenant, &proj_retail, "batch-1"),
            Err(BatchOperationError::NotFound(_))
        ));

        let mid = coordinator
            .process_chunk(&tenant, &proj_sme, "batch-1", 2, 200)
            .unwrap();
        assert_eq!(mid.status, BatchOperationStatus::Running);
        assert_eq!(mid.processed_items, 2);
        assert_eq!(mid.succeeded_items, 1);
        assert_eq!(mid.failed_items, 1);

        let done = coordinator
            .process_chunk(&tenant, &proj_sme, "batch-1", 2, 300)
            .unwrap();
        assert_eq!(done.status, BatchOperationStatus::PartiallyFailed);
        assert_eq!(done.processed_items, 3);
        assert_eq!(done.succeeded_items, 2);
        assert_eq!(done.failed_items, 1);
    }
}
